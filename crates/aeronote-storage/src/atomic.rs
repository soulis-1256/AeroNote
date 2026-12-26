use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use aeronote_domain::{DomainError, DomainResult};
use uuid::Uuid;

const SELF_WRITE_TTL: Duration = Duration::from_secs(3);
const SELF_WRITE_CAPACITY: usize = 256;

#[derive(Debug, Clone)]
struct WriteRecord {
    path: PathBuf,
    hash: [u8; 32],
    expires_at: Instant,
}

/// Short-lived ring buffer recording `(path, blake3_hash, expires_at)` before each
/// atomic write so the filesystem watcher suppresses `AeroNote`'s own writes while
/// immediately reloading genuine external edits (different hash or unrecorded path).
#[derive(Debug, Default)]
pub struct SelfWriteGuard {
    records: Mutex<VecDeque<WriteRecord>>,
}

impl SelfWriteGuard {
    /// Creates an empty self-write suppression buffer.
    #[must_use]
    pub fn new() -> Self {
        Self {
            records: Mutex::new(VecDeque::with_capacity(64)),
        }
    }

    /// Registers an imminent write to `path` with content digest `hash`.
    pub fn record(&self, path: &Path, hash: [u8; 32]) {
        let normalized = normalize_path(path);
        let now = Instant::now();
        if let Ok(mut guard) = self.records.lock() {
            prune_expired(&mut guard, now);
            if guard.len() >= SELF_WRITE_CAPACITY {
                guard.pop_front();
            }
            guard.push_back(WriteRecord {
                path: normalized,
                hash,
                expires_at: now + SELF_WRITE_TTL,
            });
        }
    }

    /// Returns `true` if `(path, current_hash)` matches a recent `AeroNote` write.
    #[must_use]
    pub fn is_self_write(&self, path: &Path, current_hash: &[u8; 32]) -> bool {
        let normalized = normalize_path(path);
        let now = Instant::now();
        if let Ok(mut guard) = self.records.lock() {
            prune_expired(&mut guard, now);
            return guard
                .iter()
                .any(|rec| rec.path == normalized && &rec.hash == current_hash);
        }
        false
    }
}

fn prune_expired(records: &mut VecDeque<WriteRecord>, now: Instant) {
    while let Some(front) = records.front() {
        if front.expires_at <= now {
            records.pop_front();
        } else {
            break;
        }
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            fs::canonicalize(parent).map_or_else(|_| path.to_path_buf(), |p| p.join(name))
        } else {
            path.to_path_buf()
        }
    })
}

/// Atomically writes `bytes` to `target_path` inside `vault_root`:
/// 1. Writes full payload into `<vault>/.aeronote/.tmp/<uuid>.tmp`.
/// 2. Calls `File::sync_all()` so data hits stable storage before rename.
/// 3. Records `(target_path, blake3_hash)` in `guard` before renaming.
/// 4. Atomically `fs::rename()`s into place on the same filesystem.
/// 5. Fsyncs the target parent directory on Unix platforms.
pub fn atomic_write_bytes(
    vault_root: &Path,
    target_path: &Path,
    bytes: &[u8],
    guard: Option<&SelfWriteGuard>,
) -> DomainResult<[u8; 32]> {
    atomic_write_bytes_inner(vault_root, target_path, bytes, guard, false)
}

/// Same crash-safe atomic write as [`atomic_write_bytes`], but restricts file permissions
/// to owner read/write (`0o600`) on Unix before renaming into place.
///
/// Used for sensitive vault material such as `device.toml`, `settings.toml` (MCP bearer token),
/// and `private/vault.key`.
pub fn atomic_write_secret_bytes(
    vault_root: &Path,
    target_path: &Path,
    bytes: &[u8],
    guard: Option<&SelfWriteGuard>,
) -> DomainResult<[u8; 32]> {
    atomic_write_bytes_inner(vault_root, target_path, bytes, guard, true)
}

fn atomic_write_bytes_inner(
    vault_root: &Path,
    target_path: &Path,
    bytes: &[u8],
    guard: Option<&SelfWriteGuard>,
    owner_only: bool,
) -> DomainResult<[u8; 32]> {
    let tmp_dir = vault_root.join(".aeronote").join(".tmp");
    fs::create_dir_all(&tmp_dir)
        .map_err(|e| DomainError::StorageFailure(format!("failed to create .tmp dir: {e}")))?;

    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            DomainError::StorageFailure(format!("failed to create parent dir: {e}"))
        })?;
    }

    let hash: [u8; 32] = *blake3::hash(bytes).as_bytes();
    let tmp_path = tmp_dir.join(format!("{}.tmp", Uuid::now_v7()));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = create_staging_file(&tmp_path, owner_only)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(DomainError::StorageFailure(format!(
            "atomic temp write failed for {}: {err}",
            target_path.display()
        )));
    }

    if let Some(g) = guard {
        g.record(target_path, hash);
    }

    if let Err(err) = fs::rename(&tmp_path, target_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(DomainError::StorageFailure(format!(
            "atomic rename failed for {}: {err}",
            target_path.display()
        )));
    }

    // Best-effort directory fsync for crash durability on POSIX filesystems.
    #[cfg(unix)]
    if let Some(parent) = target_path.parent()
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
    }

    Ok(hash)
}

fn create_staging_file(tmp_path: &Path, owner_only: bool) -> std::io::Result<File> {
    #[cfg(unix)]
    if owner_only {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(tmp_path)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        return Ok(file);
    }
    let _ = owner_only;
    File::create(tmp_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_is_crash_safe_and_leaves_no_tmp_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let guard = SelfWriteGuard::new();
        let target = dir.path().join("note.md");

        let hash1 = atomic_write_bytes(dir.path(), &target, b"first version", Some(&guard))
            .expect("first write");
        assert!(guard.is_self_write(&target, &hash1));
        assert_eq!(fs::read(&target).expect("read"), b"first version");

        // External edit has a different hash and is NOT suppressed.
        let external_hash = *blake3::hash(b"edited by neovim").as_bytes();
        assert!(!guard.is_self_write(&target, &external_hash));

        // Second atomic overwrite replaces content cleanly.
        let hash2 = atomic_write_bytes(dir.path(), &target, b"second version", Some(&guard))
            .expect("second write");
        assert_ne!(hash1, hash2);
        assert_eq!(fs::read(&target).expect("read"), b"second version");

        let tmp_entries: Vec<_> = fs::read_dir(dir.path().join(".aeronote/.tmp"))
            .expect("read tmp dir")
            .collect();
        assert!(tmp_entries.is_empty());
    }
}
