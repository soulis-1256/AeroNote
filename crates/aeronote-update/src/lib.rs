//! Blocking GitHub release checker and verified downloader shared by desktop and Android.
//! Requests only talk to GitHub's release endpoints and never send vault data, peer IDs,
//! or credentials.
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use reqwest::{blocking::Client, redirect::Policy};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

const LATEST: &str = "https://api.github.com/repos/soulis-1256/AeroNote/releases/latest";
const DOWNLOAD: &str = "https://github.com/soulis-1256/AeroNote/releases/download";
const MAX_METADATA: u64 = 1024 * 1024;
const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub enum Target {
    Linux,
    Windows,
    Android,
}

impl Target {
    fn asset(self, tag: &str) -> String {
        let suffix = match self {
            Self::Linux => "linux-x86_64.tar.gz",
            Self::Windows => "windows-x86_64.zip",
            Self::Android => "android.apk",
        };
        format!("aeronote-{tag}-{suffix}")
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    prerelease: bool,
    draft: bool,
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize, Clone)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}

/// Pins the selected release metadata and expected SHA-256 digest from the initial check.
#[derive(Debug, Clone)]
pub struct Update {
    tag: String,
    name: String,
    size: u64,
    sha256: [u8; 32],
}

fn client() -> Result<Client> {
    // Bundle WebPKI roots so desktop and Android verify TLS consistently without JNI.
    #[allow(
        deprecated,
        reason = "Use the same ring provider as the LAN stack on Android and desktop"
    )]
    let provider = rustls::crypto::ring::default_provider();
    let tls = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(rustls::RootCertStore::from_iter(
            webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
        ))
        .with_no_client_auth();
    Ok(Client::builder()
        .tls_backend_preconfigured(tls)
        .user_agent("AeroNote-Updater")
        .https_only(true)
        .redirect(Policy::custom(|attempt| {
            let url = attempt.url();
            if attempt.previous().len() < 4
                && attempt.previous().first().and_then(reqwest::Url::host_str) == Some("github.com")
                && url.scheme() == "https"
                && matches!(
                    url.host_str(),
                    Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
                )
            {
                attempt.follow()
            } else {
                attempt.error("unexpected update redirect")
            }
        }))
        .connect_timeout(Duration::from_secs(8))
        .build()?)
}

impl Update {
    pub fn check(target: Target, current: &str) -> Result<Option<Self>> {
        let response = client()?
            .get(LATEST)
            .timeout(Duration::from_secs(15))
            .send()?
            .error_for_status()?;
        let mut bytes = Vec::new();
        response.take(MAX_METADATA + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_METADATA,
            "Release metadata is too large"
        );
        Self::select(serde_json::from_slice(&bytes)?, target, current)
    }

    fn select(release: Release, target: Target, current: &str) -> Result<Option<Self>> {
        let tag = release.tag_name;
        let version = Version::parse(tag.strip_prefix('v').context("Invalid release tag")?)?;
        ensure!(
            !release.draft
                && !release.prerelease
                && version.pre.is_empty()
                && version.build.is_empty(),
            "Expected a stable release"
        );
        if !version.cmp_precedence(&Version::parse(current)?).is_gt() {
            return Ok(None);
        }
        let name = target.asset(&tag);
        let mut matching = release.assets.into_iter().filter(|a| a.name == name);
        let asset = matching.next().context("No update for this device yet")?;
        ensure!(matching.next().is_none(), "Duplicate release asset");
        ensure!(
            (1..=MAX_DOWNLOAD).contains(&asset.size),
            "Invalid release size"
        );
        let hex = asset
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .context("Missing SHA-256 digest")?;
        ensure!(hex.len() == 64, "Invalid SHA-256 digest");
        let mut sha256 = [0; 32];
        data_encoding::HEXLOWER
            .decode_mut(hex.as_bytes(), &mut sha256)
            .map_err(|e| e.error)?;
        Ok(Some(Self {
            tag,
            name,
            size: asset.size,
            sha256,
        }))
    }

    #[must_use]
    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// Downloads the pinned release asset into `dir`, returning the temporary file only
    /// after its byte length and SHA-256 digest match.
    pub fn download(&self, dir: &Path) -> Result<NamedTempFile> {
        let url = format!("{DOWNLOAD}/{}/{}", self.tag, self.name);
        let response = client()?
            .get(url)
            .timeout(Duration::from_secs(180))
            .send()?
            .error_for_status()?;
        self.stage(response, dir)
    }

    fn stage(&self, input: impl Read, dir: &Path) -> Result<NamedTempFile> {
        let mut output = NamedTempFile::new_in(dir)?;
        let mut reader = input.take(self.size + 1);
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
            output.write_all(&buffer[..n])?;
        }
        ensure!(
            reader.limit() == 1 && hash.finalize().as_slice() == self.sha256,
            "Update failed verification"
        );
        output.as_file().sync_all()?;
        output.rewind()?;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> Release {
        let assets =
            ["windows-x86_64.zip", "linux-x86_64.tar.gz", "android.apk"].map(|suffix| Asset {
                name: format!("aeronote-v0.10.0-{suffix}"),
                size: 3,
                // SHA-256 of "abc".
                digest: Some(
                    "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
                        .into(),
                ),
            });
        Release {
            tag_name: "v0.10.0".into(),
            draft: false,
            prerelease: false,
            assets: assets.into(),
        }
    }

    #[test]
    fn only_a_newer_stable_release_for_the_exact_target_is_offered() -> Result<()> {
        for (i, target) in [Target::Windows, Target::Linux, Target::Android]
            .into_iter()
            .enumerate()
        {
            let update = Update::select(release(), target, "0.9.9")?.expect("newer");
            assert_eq!(update.name, release().assets[i].name);
            for current in ["0.10.0", "0.10.0+local", "1.0.0"] {
                assert!(Update::select(release(), target, current)?.is_none());
            }
        }
        let reject = |r| assert!(Update::select(r, Target::Android, "0.4.0").is_err());
        for tag in [
            "v0.10.0-beta.1",
            "v0.10.0+build",
            "../v0.10.0",
            "v0.10",
            "0.10.0",
        ] {
            reject(Release {
                tag_name: tag.into(),
                ..release()
            });
        }
        reject(Release {
            prerelease: true,
            ..release()
        });
        reject(Release {
            draft: true,
            ..release()
        });
        let mut wrong = release();
        wrong.assets[2].name.push_str(".bak");
        reject(wrong);
        let mut duplicate = release();
        duplicate.assets.push(duplicate.assets[2].clone());
        reject(duplicate);
        Ok(())
    }

    #[test]
    fn missing_or_invalid_verification_metadata_fails_closed() {
        for digest in [
            None,
            Some("sha256:bad".into()),
            Some(format!("sha256:{}", "z".repeat(64))),
        ] {
            let mut r = release();
            r.assets[0].digest = digest;
            assert!(Update::select(r, Target::Windows, "0.4.0").is_err());
        }
        for size in [0, MAX_DOWNLOAD + 1] {
            let mut r = release();
            r.assets[1].size = size;
            assert!(Update::select(r, Target::Linux, "0.4.0").is_err());
        }
    }

    #[test]
    fn http_client_builds_with_bundled_tls_roots() -> Result<()> {
        let _ = client()?;
        Ok(())
    }

    #[test]
    fn corrupt_truncated_and_oversized_downloads_leave_no_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let update = Update::select(release(), Target::Linux, "0.4.0")?.expect("update");
        for bad in ["abd", "ab", "abcd"] {
            assert!(update.stage(bad.as_bytes(), dir.path()).is_err());
            assert_eq!(dir.path().read_dir()?.count(), 0);
        }
        let mut file = update.stage("abc".as_bytes(), dir.path())?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"abc");
        Ok(())
    }
}
