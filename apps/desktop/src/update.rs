//! In-place binary updater for user-writable desktop installs.
//! Replaces only the `aeronote` executable and never unpacks full archives or runs
//! downloaded scripts.
use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};

use aeronote_update::{Target, Update};
use anyhow::{Context, Result, bail, ensure};
use flate2::read::GzDecoder;
use tempfile::NamedTempFile;

const MAX_BINARY: u64 = 512 * 1024 * 1024;
pub const RELEASES: &str = "https://github.com/soulis-1256/AeroNote/releases/latest";

#[derive(Debug, Default)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Update),
    Managed(String),
    Installing,
    Installed(String),
    Failed(&'static str),
}

impl Status {
    pub fn presentation(&self) -> (String, Option<&'static str>) {
        match self {
            Self::Idle => ("Check GitHub for new releases.".into(), Some("Check")),
            Self::Checking => ("Checking for updates…".into(), None),
            Self::Current => ("You’re up to date.".into(), Some("Check")),
            Self::Available(update) => (format!("{} is available.", update.tag()), Some("Install")),
            Self::Managed(tag) => (
                format!("{tag} is available. Update via your package manager or GitHub Releases."),
                Some("Releases"),
            ),
            Self::Installing => ("Downloading and verifying…".into(), None),
            Self::Installed(tag) => (
                format!("{tag} installed. Quit AeroNote from the tray and reopen it."),
                None,
            ),
            Self::Failed(message) => ((*message).into(), Some("Retry")),
        }
    }

    pub fn check() -> Self {
        let target = if cfg!(target_os = "windows") {
            Target::Windows
        } else {
            Target::Linux
        };
        match Update::check(target, env!("CARGO_PKG_VERSION")) {
            Ok(Some(update)) if can_install() => Self::Available(update),
            Ok(Some(update)) => Self::Managed(update.tag().into()),
            Ok(None) => Self::Current,
            Err(error) => {
                tracing::warn!("Update check failed: {error}");
                Self::Failed("Couldn’t reach GitHub to check for updates.")
            }
        }
    }
}

fn install_path() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?;
    let home = dirs::home_dir()?;
    eligible(&path, &home).then_some(path)
}

fn can_install() -> bool {
    // Protected install folders (such as /usr/bin or Program Files) require a manual update.
    install_path().is_some_and(|path| {
        path.is_file()
            && path
                .parent()
                .is_some_and(|dir| tempfile::tempfile_in(dir).is_ok())
    })
}

fn eligible(path: &Path, home: &Path) -> bool {
    if !cfg!(target_arch = "x86_64")
        || path.ends_with("target/release/aeronote.exe")
        || path.ends_with("target/debug/aeronote.exe")
    {
        return false;
    }
    if cfg!(windows) {
        return path.ends_with("aeronote.exe");
    }
    // Covers ~/.local/bin, custom per-user prefixes, and extracted portable tarballs.
    cfg!(target_os = "linux") && path.starts_with(home) && path.ends_with("bin/aeronote")
}

pub fn install(update: &Update) -> Result<()> {
    let path = install_path().context("Unsupported install location")?;
    let dir = path
        .parent()
        .context("Expected an installation directory")?;
    let mut archive = update.download(dir)?;
    let mut binary = NamedTempFile::new_in(dir)?;
    if cfg!(windows) {
        extract_windows(archive.as_file_mut(), update.tag(), binary.as_file_mut())?;
    } else {
        extract_linux(archive.as_file_mut(), update.tag(), binary.as_file_mut())?;
    }
    ensure!(
        install_path().as_ref() == Some(&path),
        "Installation changed during download"
    );
    replace(binary, &path)
}

fn extract_linux(input: impl Read, tag: &str, output: &mut File) -> Result<()> {
    let expected = format!("aeronote-{tag}-linux-x86_64/bin/aeronote");
    let mut archive = tar::Archive::new(GzDecoder::new(input).take(MAX_BINARY + 16 * 1024 * 1024));
    for entry in archive.entries()? {
        let entry = entry?;
        if entry.path_bytes() == expected.as_bytes() {
            ensure!(
                entry.header().entry_type().is_file(),
                "Expected a regular file"
            );
            let size = entry.size();
            let header = copy_binary(entry, size, output)?;
            ensure!(
                header.starts_with(b"\x7fELF\x02\x01") && header[18..20] == [0x3e, 0],
                "Expected an x86-64 ELF executable"
            );
            return Ok(());
        }
    }
    bail!("Missing Linux executable")
}

fn extract_windows(input: impl Read + Seek, tag: &str, output: &mut File) -> Result<()> {
    let expected = format!("aeronote-{tag}-windows-x86_64/aeronote.exe");
    let mut archive = zip::ZipArchive::new(input)?;
    let entry = archive.by_name(&expected)?;
    ensure!(entry.is_file(), "Expected a regular file");
    let size = entry.size();
    let header = copy_binary(entry, size, output)?;
    let offset = u32::from_le_bytes(header[60..64].try_into()?);
    output.seek(io::SeekFrom::Start(u64::from(offset)))?;
    let mut signature = [0; 6];
    output.read_exact(&mut signature)?;
    ensure!(
        header.starts_with(b"MZ") && signature == *b"PE\0\0\x64\x86",
        "Expected an x86-64 Windows executable"
    );
    Ok(())
}

fn copy_binary(input: impl Read, size: u64, output: &mut File) -> Result<[u8; 64]> {
    ensure!((64..=MAX_BINARY).contains(&size), "Invalid executable size");
    ensure!(
        io::copy(&mut input.take(size + 1), output)? == size,
        "Incomplete executable"
    );
    output.rewind()?;
    let mut header = [0; 64];
    output.read_exact(&mut header)?;
    Ok(header)
}

fn replace(binary: NamedTempFile, path: &Path) -> Result<()> {
    let old = fs::symlink_metadata(path)?;
    ensure!(old.is_file(), "Expected an installed binary");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        binary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(old.permissions().mode() & 0o755))?;
    }
    binary.as_file().sync_all()?;
    // Hard-link the current binary as a backup without disturbing the live path,
    // then atomically rename the new binary into place below.
    #[cfg(target_os = "linux")]
    {
        let dir = tempfile::tempdir_in(path.parent().context("Missing install folder")?)?;
        let backup = dir.path().join("previous");
        fs::hard_link(path, &backup)?;
        fs::rename(backup, path.with_extension("previous"))?;
    }
    // Windows allows renaming a running executable, though not overwriting it directly.
    #[cfg(windows)]
    let previous = path.with_extension("exe.previous");
    #[cfg(windows)]
    fs::rename(path, &previous)?;
    if let Err(error) = binary.persist(path) {
        #[cfg(windows)]
        fs::rename(previous, path).context("Restore aeronote.exe.previous manually")?;
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use flate2::{Compression, write::GzEncoder};
    use zip::write::SimpleFileOptions;

    use super::*;

    fn tarball(path: &str, data: &[u8]) -> Result<Vec<u8>> {
        let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        archive.append_data(&mut header, path, data)?;
        Ok(archive.into_inner()?.finish()?)
    }

    #[test]
    fn only_the_expected_archive_member_and_architecture_can_be_staged() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        let mut elf = [0; 64];
        elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
        elf[18] = 0x3e;
        let path = "aeronote-v1.2.3-linux-x86_64/bin/aeronote";
        for (name, data) in [(path, &[0; 64]), ("unrelated/bin/aeronote", &elf)] {
            assert!(extract_linux(&tarball(name, data)?[..], "v1.2.3", &mut file).is_err());
        }
        let mut file = tempfile::tempfile()?;
        extract_linux(&tarball(path, &elf)?[..], "v1.2.3", &mut file)?;
        assert_eq!(file.metadata()?.len(), 64);

        let mut pe = [0; 70];
        pe[..2].copy_from_slice(b"MZ");
        pe[60] = 64;
        pe[64..].copy_from_slice(b"PE\0\0\x64\x86");
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(
            "aeronote-v1.2.3-windows-x86_64/aeronote.exe",
            SimpleFileOptions::default(),
        )?;
        zip.write_all(&pe)?;
        let bytes = zip.finish()?.into_inner();
        let mut file = tempfile::tempfile()?;
        assert!(extract_windows(Cursor::new(&bytes), "v1.2.4", &mut file).is_err());
        extract_windows(Cursor::new(bytes), "v1.2.3", &mut file)?;
        assert_eq!(file.metadata()?.len(), 70);
        Ok(())
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn user_install_is_replaceable_but_package_and_build_paths_are_not() {
        let home = Path::new("/home/test");
        assert!(eligible(&home.join(".local/bin/aeronote"), home));
        assert!(!eligible(Path::new("/usr/bin/aeronote"), home));
        assert!(!eligible(
            &home.join("source/target/release/aeronote"),
            home
        ));
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn windows_zip_is_replaceable_but_development_builds_are_not() {
        let home = Path::new("C:/Users/Test");
        assert!(eligible(
            &home.join("Downloads/AeroNote/aeronote.exe"),
            home
        ));
        for path in [
            "target/debug/aeronote.exe",
            "target/release/aeronote.exe",
            "other.exe",
        ] {
            assert!(!eligible(&home.join(path), home));
        }
    }

    #[test]
    fn replacement_keeps_a_backup_and_stops_if_it_cannot_be_created() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(if cfg!(windows) {
            "aeronote.exe"
        } else {
            "aeronote"
        });
        let backup = dir.path().join(if cfg!(windows) {
            "aeronote.exe.previous"
        } else {
            "aeronote.previous"
        });
        fs::write(&path, "installed")?;
        fs::create_dir(&backup)?;
        assert!(replace(NamedTempFile::new_in(dir.path())?, &path).is_err());
        assert_eq!(fs::read(&path)?, b"installed");
        fs::remove_dir(&backup)?;
        let mut binary = NamedTempFile::new_in(dir.path())?;
        binary.write_all(b"update")?;
        replace(binary, &path)?;
        assert_eq!(fs::read(&path)?, b"update");
        assert_eq!(fs::read(&backup)?, b"installed");

        let mut next = NamedTempFile::new_in(dir.path())?;
        next.write_all(b"update-2")?;
        replace(next, &path)?;
        assert_eq!(fs::read(&path)?, b"update-2");
        assert_eq!(fs::read(&backup)?, b"update");
        Ok(())
    }
}
