use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use aeronote_domain::{DomainError, DomainResult};
use notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_mini::{DebounceEventResult, DebouncedEventBatch, Debouncer, new_debouncer};
use tracing::warn;

use crate::atomic::SelfWriteGuard;

/// External disk events surfaced by `VaultWatcher` after self-write suppression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    /// A `.md`, `.md.enc`, or `vault.key` file was created or modified externally.
    FileChanged(PathBuf),
    /// A watched file was removed externally.
    FileRemoved(PathBuf),
    /// The OS watcher reported missed events; trigger a full disk rescan.
    RescanRequired,
}

/// Debounced filesystem watcher over `<vault>` with BLAKE3 self-write suppression.
pub struct VaultWatcher {
    _debouncer: Debouncer<RecommendedWatcher>,
}

impl std::fmt::Debug for VaultWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultWatcher").finish_non_exhaustive()
    }
}

impl VaultWatcher {
    /// Starts watching `vault_root`, ignoring `.aeronote/` and suppressing `AeroNote`'s
    /// own atomic writes using `self_writes`.
    pub fn start(
        vault_root: &Path,
        self_writes: Arc<SelfWriteGuard>,
    ) -> DomainResult<(Self, Receiver<WatchEvent>)> {
        let root = std::fs::canonicalize(vault_root).unwrap_or_else(|_| vault_root.to_path_buf());
        let (tx, rx) = mpsc::channel::<WatchEvent>();

        let root_for_cb = root.clone();
        let mut debouncer = new_debouncer(
            Duration::from_millis(120),
            move |res: DebounceEventResult| match res {
                Ok(DebouncedEventBatch::Events(events)) => {
                    for ev in events {
                        let path = ev.path;
                        if !is_relevant_vault_path(&root_for_cb, &path) {
                            continue;
                        }
                        if path.exists() {
                            if let Ok(bytes) = std::fs::read(&path) {
                                let hash = *blake3::hash(&bytes).as_bytes();
                                if self_writes.is_self_write(&path, &hash) {
                                    continue;
                                }
                                let _ = tx.send(WatchEvent::FileChanged(path));
                            }
                        } else {
                            let _ = tx.send(WatchEvent::FileRemoved(path));
                        }
                    }
                }
                Ok(DebouncedEventBatch::Rescan) => {
                    let _ = tx.send(WatchEvent::RescanRequired);
                }
                Ok(_) => {}
                Err(err) => {
                    warn!("vault filesystem watcher error: {err}");
                }
            },
        )
        .map_err(|e| DomainError::StorageFailure(format!("failed to start watcher: {e}")))?;

        debouncer
            .watcher()
            .watch(&root, RecursiveMode::Recursive)
            .map_err(|e| DomainError::StorageFailure(format!("failed to watch vault root: {e}")))?;

        Ok((
            Self {
                _debouncer: debouncer,
            },
            rx,
        ))
    }
}

fn is_relevant_vault_path(vault_root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(vault_root) else {
        return false;
    };
    let mut comps = rel.components();
    let Some(first) = comps.next() else {
        return false;
    };
    let first_str = first.as_os_str().to_string_lossy();
    if first_str.starts_with('.') {
        // Ignore `.aeronote/` and hidden dotfiles.
        return false;
    }
    if first_str == "archive" {
        if let Some(second) = comps.next()
            && comps.next().is_none()
        {
            let name = second.as_os_str().to_string_lossy();
            return !name.starts_with('.')
                && Path::new(name.as_ref())
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
        }
        return false;
    }
    if first_str == "attachments" {
        if let Some(second) = comps.next()
            && comps.next().is_none()
        {
            let name = second.as_os_str().to_string_lossy();
            return crate::attachments::is_public_attachment_path(&format!("attachments/{name}"));
        }
        return false;
    }
    if first_str == "private" {
        return match (comps.next(), comps.next(), comps.next()) {
            (Some(second), None, None) => {
                let name = second.as_os_str().to_string_lossy();
                name == "vault.key" || name.ends_with(".md.enc")
            }
            (Some(mid), Some(leaf), None) if mid.as_os_str().to_string_lossy() == "attachments" => {
                let name = leaf.as_os_str().to_string_lossy();
                crate::attachments::is_private_attachment_path(&format!(
                    "private/attachments/{name}"
                ))
            }
            _ => false,
        };
    }
    // Top-level public `.md` file
    comps.next().is_none()
        && Path::new(first_str.as_ref())
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}
