use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use aeronote_crypto::{KdfParams, VaultDek};
use aeronote_domain::{
    ConflictRecord, ConflictResolution, DeviceKind, DomainError, DomainResult, EngineEvent,
    Frontmatter, Hlc, HlcClock, Note, NoteFilter, NoteId, NoteKind, NoteRepository,
    NoteScopeFilter, NoteSort, NoteSummary, PeerId, PeerInfo, SearchHit, SyncEntry,
    SyncMetadataStore, SyncState, VaultStats, normalize_tags, slugify_title,
};
use aeronote_storage::{
    AttachmentFormat, MAX_ATTACHMENT_BYTES, VaultStorage, VaultWatcher, WatchEvent,
    is_private_attachment_path, is_public_attachment_path, normalize_attachment_ref,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tracing::{debug, warn};

use crate::config::{AppSettings, DeviceIdentityConfig, PairedPeerRecord, PeersConfig};
use crate::vault::PrivateVaultManager;

const EVENT_CHANNEL_CAPACITY: usize = 256;
const AUDIT_RING_CAPACITY: usize = 64;

/// Configuration options when opening a `AeroNoteEngine`.
#[derive(Debug, Clone)]
pub struct EngineOptions {
    /// Path to the vault root directory (e.g. `~/Documents/AeroNote`).
    pub vault_path: PathBuf,
    /// Local device form factor (`Desktop` or `Mobile`).
    pub device_kind: DeviceKind,
    /// Whether to spawn the `notify` filesystem watcher task.
    pub enable_watcher: bool,
    /// Whether to spawn the Private Vault inactivity auto-lock watchdog task.
    pub enable_auto_lock: bool,
    /// Explicit Argon2id parameters for Private Vault initialization & PIN rotation.
    pub kdf_params: KdfParams,
}

impl EngineOptions {
    /// Standard production options using OWASP Argon2id parameters (`m=65536, t=3, p=1`).
    #[must_use]
    pub fn new(vault_path: impl Into<PathBuf>) -> Self {
        Self {
            vault_path: vault_path.into(),
            device_kind: DeviceKind::Desktop,
            enable_watcher: true,
            enable_auto_lock: true,
            kdf_params: KdfParams::owasp_default(),
        }
    }
}

/// Request payload for creating a new note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateNoteRequest {
    /// Note title (can be empty; UI renders `"Untitled"`).
    pub title: String,
    /// Raw Markdown body.
    pub content: String,
    /// Optional tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Pin on creation.
    #[serde(default)]
    pub pinned: bool,
    /// Done on creation.
    #[serde(default)]
    pub done: bool,
    /// Create inside the encrypted Private Vault (`requires unlocked vault`).
    #[serde(default)]
    pub private: bool,
}

/// Request payload for updating an existing note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateNoteRequest {
    /// Target note ID.
    pub id: NoteId,
    /// Optional replacement title.
    pub title: Option<String>,
    /// Optional replacement Markdown body.
    pub content: Option<String>,
    /// Optional replacement tags.
    pub tags: Option<Vec<String>>,
    /// Optional optimistic concurrency guard (`updated_at` must match if supplied).
    pub expected_updated_at: Option<DateTime<Utc>>,
}

/// Targeted patch operation for `patch_note`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum NotePatch {
    /// Search-and-replace substring inside the note body.
    ReplaceText {
        /// Exact substring to find.
        find: String,
        /// Replacement text.
        replace: String,
        /// Replace all occurrences (`true`) or only the first (`false`).
        #[serde(default)]
        replace_all: bool,
    },
    /// Toggle the `index`-th Markdown checklist item (`- [ ]` ↔ `- [x]`).
    ToggleChecklistItem {
        /// Zero-based checklist item index.
        index: usize,
    },
}

/// Tag mutation operation for `set_tags`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "mode")]
pub enum TagOperation {
    /// Add tags (normalized and deduplicated).
    Add {
        /// Tags to add.
        tags: Vec<String>,
    },
    /// Remove matching normalized tags.
    Remove {
        /// Tags to remove.
        tags: Vec<String>,
    },
    /// Replace the entire tag list.
    Replace {
        /// New tag list.
        tags: Vec<String>,
    },
}

/// Decoded vault image attachment returned to Desktop and Android previews.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentData {
    /// Canonical vault-relative path (`attachments/<hash>.<ext>` or `private/attachments/<uuid>.enc`).
    pub rel_path: String,
    /// Normalized lowercase image extension (`png`, `jpg`, `webp`, `gif`).
    pub extension: String,
    /// Canonical MIME type (`image/png`, `image/jpeg`, `image/webp`, `image/gif`).
    pub mime_type: String,
    /// Raw decoded image bytes (decrypted in memory only for private attachments).
    pub bytes: Vec<u8>,
}

/// Live MCP activity audit entry stored in the in-memory ring buffer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAuditEntry {
    /// Client identifier (e.g. `stdio`, `http`, or MCP client name).
    pub client: String,
    /// MCP tool or resource name.
    pub tool: String,
    /// Short public title, omitted for private notes and unsuccessful requests.
    pub target: Option<String>,
    /// UTC timestamp of invocation.
    pub timestamp: DateTime<Utc>,
    /// Outcome code safe for display logic. Never contains raw error details.
    pub outcome: String,
    /// Whether the call succeeded.
    pub success: bool,
}

pub(crate) struct EngineInner {
    // Serializes note writes across UI edits, watcher reloads, MCP calls, LAN sync,
    // and conflict resolution. Reentrant so compound commands can call guarded helpers.
    pub(crate) writes: parking_lot::ReentrantMutex<()>,
    storage: Arc<VaultStorage>,
    pub(crate) vault: PrivateVaultManager,
    clock: Mutex<HlcClock>,
    device: RwLock<DeviceIdentityConfig>,
    peers: RwLock<PeersConfig>,
    settings: RwLock<AppSettings>,
    sync_state: RwLock<SyncState>,
    audit_log: Mutex<VecDeque<McpAuditEntry>>,
    pub(crate) sync_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pub(crate) sync_lifecycle: tokio::sync::Mutex<()>,
    sync_node: RwLock<Option<Arc<aeronote_sync::LanSyncNode>>>,
    events_tx: broadcast::Sender<EngineEvent>,
    /// Broadcasts sync-dirty notifications (`None` = local/external change for all peers,
    /// `Some(source_peer)` = sync-applied change that must not echo back to `source_peer`).
    pub(crate) sync_dirty_tx: broadcast::Sender<Option<PeerId>>,
    watcher: Mutex<Option<VaultWatcher>>,
    shutdown_tx: tokio::sync::watch::Sender<bool>,
}

/// Unified async application engine shared by Desktop GPUI, Android `UniFFI`,
/// CLI commands, MCP server, and LAN sync.
#[derive(Clone)]
pub struct AeroNoteEngine {
    pub(crate) inner: Arc<EngineInner>,
    agent_write: bool,
}

impl std::fmt::Debug for AeroNoteEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AeroNoteEngine")
            .field("vault_path", &self.inner.storage.vault_root())
            .field("agent_write", &self.agent_write)
            .field("vault_unlocked", &self.inner.vault.is_unlocked())
            .finish()
    }
}

impl AeroNoteEngine {
    /// Opens a `AeroNoteEngine` at `vault_path` with production defaults.
    pub fn open(vault_path: impl Into<PathBuf>) -> DomainResult<Self> {
        Self::open_with_options(&EngineOptions::new(vault_path))
    }

    /// Opens a `AeroNoteEngine` with explicit `EngineOptions`.
    pub fn open_with_options(options: &EngineOptions) -> DomainResult<Self> {
        let storage = Arc::new(VaultStorage::open(&options.vault_path)?);
        let device =
            DeviceIdentityConfig::load_or_create(storage.vault_root(), options.device_kind)?;
        let peers = PeersConfig::load_or_create(storage.vault_root())?;
        let settings = AppSettings::load_or_create(storage.vault_root())?;

        let persisted_hlc = storage.highest_hlc()?.unwrap_or(Hlc::ZERO);
        let clock = HlcClock::from_persisted(device.node_id_prefix, persisted_hlc);

        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let (sync_dirty_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);

        let engine = Self {
            agent_write: false,
            inner: Arc::new(EngineInner {
                sync_task: Mutex::default(),
                sync_lifecycle: tokio::sync::Mutex::default(),
                storage,
                writes: parking_lot::ReentrantMutex::new(()),
                vault: PrivateVaultManager::new(options.kdf_params),
                clock: Mutex::new(clock),
                device: RwLock::new(device),
                peers: RwLock::new(peers),
                settings: RwLock::new(settings),
                sync_state: RwLock::new(SyncState::Idle),
                audit_log: Mutex::new(VecDeque::with_capacity(AUDIT_RING_CAPACITY)),
                sync_node: RwLock::new(None),
                events_tx,
                sync_dirty_tx,
                watcher: Mutex::new(None),
                shutdown_tx,
            }),
        };

        // Always reconcile disk files into the disposable SQLite FTS5 index on startup.
        let initial_hlc = engine.next_hlc();
        let _ = engine.inner.storage.rebuild_index(initial_hlc)?;

        engine.reconcile_conflicts();
        if let Err(e) = engine.clean_trash() {
            warn!("Trash cleanup: {e}");
        }
        // Start filesystem watcher and auto-lock watchdog if a Tokio runtime is active.
        if tokio::runtime::Handle::try_current().is_ok() {
            if options.enable_watcher {
                engine.spawn_watcher(shutdown_rx.clone())?;
            }
            if options.enable_auto_lock {
                engine.spawn_auto_lock_watchdog(shutdown_rx);
            }
        }

        Ok(engine)
    }

    /// Signals background watcher & auto-lock tasks to stop cleanly.
    pub fn shutdown(&self) {
        self.stop_auto_sync();
        let _ = self.inner.shutdown_tx.send(true);
        if let Ok(mut w) = self.inner.watcher.lock() {
            *w = None;
        }
    }

    /// Returns the vault root directory path.
    #[must_use]
    pub fn vault_path(&self) -> &Path {
        self.inner.storage.vault_root()
    }

    /// Exposes the underlying `VaultStorage` handle (used by `aeronote-sync` in Phase 3).
    #[must_use]
    pub fn storage(&self) -> Arc<VaultStorage> {
        Arc::clone(&self.inner.storage)
    }

    /// Subscribes to the live broadcast stream of `EngineEvent`s.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.inner.events_tx.subscribe()
    }

    /// Emits a local/external event to all subscribers and schedules auto-sync for all peers
    /// when the event represents a vault mutation.
    pub fn emit(&self, event: EngineEvent) {
        let dirty = matches!(
            event,
            EngineEvent::NoteCreated { .. }
                | EngineEvent::NoteUpdated { .. }
                | EngineEvent::NoteDeleted { .. }
                | EngineEvent::ExternalChangeReloaded { .. }
                | EngineEvent::IndexRebuilt { .. }
                | EngineEvent::ConflictResolved { .. }
        );
        let _ = self.inner.events_tx.send(event);
        if dirty {
            self.notify_sync_dirty(None);
        }
    }

    /// Emits a sync-applied event to UI subscribers while excluding `source_peer` from
    /// auto-sync wakeup so incoming sync transfers never echo back to their sender.
    pub(crate) fn emit_from_sync(&self, event: EngineEvent, source_peer: Option<&PeerId>) {
        let _ = self.inner.events_tx.send(event);
        self.notify_sync_dirty(source_peer.cloned());
    }

    pub(crate) fn notify_sync_dirty(&self, exclude_peer: Option<PeerId>) {
        let _ = self.inner.sync_dirty_tx.send(exclude_peer);
    }

    /// Generates the next strictly monotonic Hybrid Logical Clock timestamp.
    #[must_use]
    pub fn next_hlc(&self) -> Hlc {
        let now_ms = current_unix_ms();
        self.inner
            .clock
            .lock()
            .map_or_else(|_| Hlc::new(now_ms, 0, 0), |mut clock| clock.tick(now_ms))
    }

    /// Advances the local HLC upon receiving a remote peer's HLC.
    #[must_use]
    pub fn receive_hlc(&self, remote: Hlc) -> Hlc {
        let now_ms = current_unix_ms();
        self.inner.clock.lock().map_or_else(
            |_| Hlc::new(now_ms, 0, 0),
            |mut clock| clock.receive(now_ms, remote),
        )
    }

    // -------------------------------------------------------------------------
    // Device, Peers & Settings
    // -------------------------------------------------------------------------

    /// Returns a snapshot of the local device identity configuration.
    pub fn device_identity(&self) -> DomainResult<DeviceIdentityConfig> {
        self.inner
            .device
            .read()
            .map(|g| g.clone())
            .map_err(|_| DomainError::StorageFailure("device config lock poisoned".to_owned()))
    }

    /// Updates the friendly local device name and persists `device.toml`.
    pub fn set_device_name(&self, name: impl Into<String>) -> DomainResult<DeviceIdentityConfig> {
        let trimmed = name.into().trim().to_owned();
        if trimmed.is_empty() {
            return Err(DomainError::InvalidInput(
                "device name must not be empty".to_owned(),
            ));
        }
        let mut guard =
            self.inner.device.write().map_err(|_| {
                DomainError::StorageFailure("device config lock poisoned".to_owned())
            })?;
        guard.device_name = trimmed;
        guard.save(self.vault_path())?;
        let ident = guard.clone();
        drop(guard);
        if let Some(node) = self.active_sync_node() {
            node.update_advertised_identity();
        }
        Ok(ident)
    }

    /// Returns a snapshot of persistent `AppSettings`.
    pub fn settings(&self) -> DomainResult<AppSettings> {
        self.inner
            .settings
            .read()
            .map(|g| g.clone())
            .map_err(|_| DomainError::StorageFailure("settings lock poisoned".to_owned()))
    }

    /// Mutates and atomically persists `AppSettings`.
    pub fn update_settings<F>(&self, mutate: F) -> DomainResult<AppSettings>
    where
        F: FnOnce(&mut AppSettings),
    {
        let mut guard = self
            .inner
            .settings
            .write()
            .map_err(|_| DomainError::StorageFailure("settings lock poisoned".to_owned()))?;
        mutate(&mut guard);
        guard.save(self.vault_path())?;
        Ok(guard.clone())
    }

    /// Lists all pinned paired peers from `peers.toml`.
    pub fn paired_peers(&self) -> DomainResult<Vec<PairedPeerRecord>> {
        self.inner
            .peers
            .read()
            .map(|g| g.peers.clone())
            .map_err(|_| DomainError::StorageFailure("peers lock poisoned".to_owned()))
    }

    /// Pins a paired peer in `peers.toml` and emits `EngineEvent::PeerUpdated`.
    pub fn add_paired_peer(&self, record: PairedPeerRecord) -> DomainResult<()> {
        let info = record.to_peer_info(true, None);
        {
            let mut guard = self
                .inner
                .peers
                .write()
                .map_err(|_| DomainError::StorageFailure("peers lock poisoned".to_owned()))?;
            guard.upsert(record);
            guard.save(self.vault_path())?;
        }
        self.emit(EngineEvent::PeerUpdated { peer: info });
        Ok(())
    }

    /// Unpins a peer from `peers.toml` (notes stay intact on both devices).
    pub fn remove_paired_peer(&self, peer_id: &PeerId) -> DomainResult<bool> {
        let removed_info = {
            let mut guard = self
                .inner
                .peers
                .write()
                .map_err(|_| DomainError::StorageFailure("peers lock poisoned".to_owned()))?;
            let existing = guard.peers.iter().find(|p| &p.id == peer_id).cloned();
            let removed = guard.remove(peer_id);
            if removed {
                guard.save(self.vault_path())?;
            }
            existing.filter(|_| removed)
        };
        if let Some(rec) = removed_info {
            self.update_settings(|s| {
                s.remote_addresses.remove(peer_id.as_str());
            })?;
            self.emit(EngineEvent::PeerUpdated {
                peer: PeerInfo {
                    id: rec.id,
                    name: rec.name,
                    device_kind: rec.device_kind,
                    paired: false,
                    online: false,
                    local_ip: rec.last_ip,
                    paired_at: None,
                    last_synced_at: rec.last_synced_at,
                },
            });
            return Ok(true);
        }
        Ok(false)
    }

    /// Checks whether a peer is currently pinned in `peers.toml`.
    pub fn is_peer_paired(&self, peer_id: &PeerId) -> DomainResult<bool> {
        self.inner
            .peers
            .read()
            .map(|g| g.is_paired(peer_id))
            .map_err(|_| DomainError::StorageFailure("peers lock poisoned".to_owned()))
    }

    /// Updates `last_synced_at` (and latest known IP) for a paired peer, clears any stale
    /// sync error state after a successful incoming or outgoing sync, and emits `PeerUpdated`.
    pub fn mark_peer_last_synced(
        &self,
        peer_id: &PeerId,
        synced_at: DateTime<Utc>,
    ) -> DomainResult<()> {
        let live_ip = self.active_sync_node().and_then(|n| {
            n.discovered_peers()
                .into_iter()
                .find(|p| &p.id == peer_id)
                .and_then(|p| p.local_ip)
        });
        let updated_info = {
            let mut guard = self
                .inner
                .peers
                .write()
                .map_err(|_| DomainError::StorageFailure("peers lock poisoned".to_owned()))?;
            let info = if let Some(rec) = guard.peers.iter_mut().find(|p| &p.id == peer_id) {
                rec.last_synced_at = Some(synced_at);
                if live_ip.is_some() {
                    rec.last_ip.clone_from(&live_ip);
                }
                Some(rec.to_peer_info(true, live_ip))
            } else {
                None
            };
            if info.is_some() {
                guard.save(self.vault_path())?;
            }
            info
        };
        if matches!(self.sync_state(), SyncState::Error { .. }) {
            self.set_sync_state(SyncState::Completed { synced_at });
        }
        if let Some(peer) = updated_info {
            self.emit(EngineEvent::PeerUpdated { peer });
        }
        Ok(())
    }

    pub(crate) fn reload_unlocked_private_vault(&self) -> DomainResult<()> {
        self.inner.vault.reload_if_unlocked(&self.inner.storage)
    }

    pub(crate) fn active_sync_node(&self) -> Option<Arc<aeronote_sync::LanSyncNode>> {
        self.inner.sync_node.read().ok().and_then(|g| g.clone())
    }

    pub(crate) fn set_active_sync_node(&self, node: Option<Arc<aeronote_sync::LanSyncNode>>) {
        if let Ok(mut guard) = self.inner.sync_node.write() {
            *guard = node;
        }
    }

    pub(crate) fn take_active_sync_node(&self) -> Option<Arc<aeronote_sync::LanSyncNode>> {
        self.inner.sync_node.write().ok().and_then(|mut g| g.take())
    }

    /// Returns the current LAN sync status.
    #[must_use]
    pub fn sync_state(&self) -> SyncState {
        self.inner
            .sync_state
            .read()
            .map_or(SyncState::Idle, |g| g.clone())
    }

    /// Updates the LAN sync status and emits `EngineEvent::SyncStatusChanged`.
    pub fn set_sync_state(&self, status: SyncState) {
        if let Ok(mut guard) = self.inner.sync_state.write() {
            *guard = status.clone();
        }
        self.emit(EngineEvent::SyncStatusChanged { status });
    }

    /// Clears a surfaced `SyncState::Error` back to `SyncState::Idle`.
    pub fn clear_sync_error(&self) {
        if matches!(self.sync_state(), SyncState::Error { .. }) {
            self.set_sync_state(SyncState::Idle);
        }
    }

    // -------------------------------------------------------------------------
    // MCP Audit Trail
    // -------------------------------------------------------------------------

    /// Appends an entry into the in-memory MCP activity ring buffer (newest first).
    pub fn record_mcp_audit(&self, entry: McpAuditEntry) {
        if let Ok(mut log) = self.inner.audit_log.lock() {
            if log.len() >= AUDIT_RING_CAPACITY {
                log.pop_back();
            }
            log.push_front(entry);
        }
        self.emit(EngineEvent::McpAuditRecorded);
    }

    /// Returns recent MCP tool invocations (newest first).
    #[must_use]
    pub fn recent_mcp_audit(&self, limit: usize) -> Vec<McpAuditEntry> {
        self.inner.audit_log.lock().map_or_else(
            |_| Vec::new(),
            |log| log.iter().take(limit).cloned().collect(),
        )
    }

    // -------------------------------------------------------------------------
    // Private Vault Lifecycle
    // -------------------------------------------------------------------------

    /// Returns `true` if `private/vault.key` has been initialized.
    pub fn is_vault_initialized(&self) -> DomainResult<bool> {
        PrivateVaultManager::is_initialized(&self.inner.storage)
    }

    /// Returns `true` if the Private Vault is currently unlocked in memory.
    #[must_use]
    pub fn is_vault_unlocked(&self) -> bool {
        self.inner.vault.is_unlocked()
    }

    /// Initializes the Private Vault with a new PIN and unlocks it.
    pub fn setup_vault(&self, pin: &str) -> DomainResult<()> {
        self.inner.vault.setup(&self.inner.storage, pin)?;
        self.record_vault_key_sync_entry()?;
        self.reconcile_conflicts();
        self.emit(EngineEvent::VaultUnlocked);
        Ok(())
    }

    /// Unlocks the Private Vault with `pin`, returning the number of decrypted notes.
    pub fn unlock_vault(&self, pin: &str) -> DomainResult<usize> {
        let _write = self.inner.writes.lock();
        let count = self.inner.vault.unlock(&self.inner.storage, pin)?;
        self.reconcile_conflicts();
        self.emit(EngineEvent::VaultUnlocked);
        if let Err(err) = self.clean_trash() {
            warn!("Trash cleanup on unlock: {err}");
        }
        Ok(count)
    }

    /// Unlocks the Private Vault using a DEK retrieved from Android BiometricPrompt/Keystore.
    pub fn unlock_vault_with_dek(&self, dek: VaultDek) -> DomainResult<usize> {
        let _write = self.inner.writes.lock();
        let count = self.inner.vault.unlock_with_dek(&self.inner.storage, dek)?;
        self.reconcile_conflicts();
        self.emit(EngineEvent::VaultUnlocked);
        if let Err(err) = self.clean_trash() {
            warn!("Trash cleanup on biometric unlock: {err}");
        }
        Ok(count)
    }

    /// Returns a cloned DEK while unlocked (for Android Keystore biometric enrollment).
    pub fn clone_unlocked_dek(&self) -> DomainResult<VaultDek> {
        self.inner.vault.clone_unlocked_dek()
    }

    /// Immediately locks the Private Vault, zeroizing the DEK and revoking MCP vault access.
    #[must_use]
    pub fn lock_vault(&self) -> bool {
        let _write = self.inner.writes.lock();
        if self.is_vault_unlocked()
            && let Err(err) = self.clean_trash()
        {
            warn!("Trash cleanup before lock: {err}");
        }
        let was_unlocked = self.inner.vault.lock();
        if was_unlocked {
            self.emit(EngineEvent::VaultLocked);
        }
        was_unlocked
    }

    /// Verifies `pin` against `private/vault.key` without changing vault lock state.
    pub fn verify_vault_pin(&self, pin: &str) -> DomainResult<bool> {
        self.inner.vault.verify_pin(&self.inner.storage, pin)
    }

    /// Changes the Private Vault PIN instantaneously without re-encrypting `.md.enc` notes.
    pub fn change_vault_pin(&self, old_pin: &str, new_pin: &str) -> DomainResult<()> {
        self.inner
            .vault
            .change_pin(&self.inner.storage, old_pin, new_pin)?;
        self.record_vault_key_sync_entry()
    }

    /// Resets the Private Vault inactivity countdown timer.
    pub fn touch_vault_activity(&self) {
        self.inner.vault.touch_activity();
    }

    /// Returns remaining seconds until auto-lock, or `None` if locked.
    pub fn auto_lock_remaining_secs(&self) -> DomainResult<Option<u64>> {
        let mins = self.settings()?.auto_lock_minutes;
        Ok(self.inner.vault.remaining_seconds(mins))
    }

    /// Explicitly grants or revokes MCP access to Private Vault notes for the current unlocked session.
    pub fn set_mcp_private_vault_access(&self, allowed: bool) -> DomainResult<()> {
        self.inner.vault.set_mcp_access_granted(allowed)
    }

    /// Returns `true` ONLY if the Private Vault is currently unlocked AND the user opted in.
    #[must_use]
    pub fn is_mcp_private_vault_access_allowed(&self) -> bool {
        self.inner.vault.is_mcp_access_allowed()
    }

    // -------------------------------------------------------------------------
    // Notes CRUD, Query & Search
    // -------------------------------------------------------------------------

    /// Rebuilds the disposable SQLite FTS5 index from on-disk `.md` files and reloads
    /// any unlocked private notes.
    pub fn rebuild_index(&self) -> DomainResult<usize> {
        let _write = self.inner.writes.lock();
        let hlc = self.next_hlc();
        let count = self.inner.storage.rebuild_index(hlc)?;
        self.inner.vault.reload_if_unlocked(&self.inner.storage)?;
        self.reconcile_conflicts();
        self.emit(EngineEvent::IndexRebuilt { count });
        Ok(count)
    }

    /// Lists notes matching `filter` across public and/or unlocked private scopes.
    pub fn list_notes(&self, filter: &NoteFilter) -> DomainResult<Vec<NoteSummary>> {
        let mut notes = match filter.scope {
            NoteScopeFilter::PublicOnly => self.inner.storage.list_public(filter)?,
            NoteScopeFilter::PrivateOnly => self.inner.vault.list_notes(filter)?,
            NoteScopeFilter::AllUnlocked => {
                let mut unbounded = filter.clone();
                unbounded.limit = None;
                let mut combined = self.inner.storage.list_public(&unbounded)?;
                if self.is_vault_unlocked() {
                    combined.extend(self.inner.vault.list_notes(&unbounded)?);
                }
                sort_summaries(&mut combined, filter.sort);
                if let Some(limit) = filter.limit {
                    combined.truncate(limit);
                }
                combined
            }
        };
        aeronote_domain::separate_summary_colors(&mut notes);
        Ok(notes)
    }

    /// Full-text search across SQLite FTS5 (public) and/or in-memory unlocked private notes.
    pub fn search_notes(&self, query: &str, filter: &NoteFilter) -> DomainResult<Vec<SearchHit>> {
        let mut hits = match filter.scope {
            NoteScopeFilter::PublicOnly => self.inner.storage.search_public(query, filter)?,
            NoteScopeFilter::PrivateOnly => self.inner.vault.search_notes(query, filter)?,
            NoteScopeFilter::AllUnlocked => {
                let mut unbounded = filter.clone();
                unbounded.limit = None;
                let mut combined = self.inner.storage.search_public(query, &unbounded)?;
                if self.is_vault_unlocked() {
                    combined.extend(self.inner.vault.search_notes(query, &unbounded)?);
                }
                combined.sort_by(|a, b| {
                    b.score
                        .total_cmp(&a.score)
                        .then_with(|| b.note.updated_at.cmp(&a.note.updated_at))
                });
                if let Some(limit) = filter.limit {
                    combined.truncate(limit);
                }
                combined
            }
        };
        let mut hues: Vec<u8> = hits.iter().map(|h| h.note.color_index).collect();
        aeronote_domain::separate_note_colors(&mut hues);
        for (hit, hue) in hits.iter_mut().zip(hues) {
            hit.note.color_index = hue;
        }
        Ok(hits)
    }

    /// Loads a full note by `NoteId` (checks public index first, then unlocked private cache).
    pub fn get_note(&self, id: NoteId) -> DomainResult<Note> {
        match self.inner.storage.load_public(id) {
            Ok(note) => return Ok(note),
            Err(DomainError::NoteNotFound(_)) => {}
            Err(err) => return Err(err),
        }
        if self.is_vault_unlocked()
            && let Some(private_note) = self.inner.vault.get_note(id)?
        {
            if self.agent_write && !self.is_mcp_private_vault_access_allowed() {
                return Err(DomainError::AccessDenied(
                    "Private Vault access is disabled".to_owned(),
                ));
            }
            return Ok(private_note);
        }
        // Check if this ID exists as a locked private file so callers get VaultLocked instead of NotFound.
        if self
            .inner
            .storage
            .vault_root()
            .join(format!("private/{id}.md.enc"))
            .exists()
        {
            return Err(DomainError::VaultLocked);
        }
        Err(DomainError::NoteNotFound(id.to_string()))
    }

    /// Loads a note by `NoteId` string or `.md` filename, honoring `allow_private` safety policy.
    pub fn get_note_by_key(&self, key: &str, allow_private: bool) -> DomainResult<Note> {
        if let Ok(note) = self.inner.storage.load_public_by_id_or_filename(key) {
            return Ok(note);
        }
        if let Ok(id) = key.parse::<NoteId>() {
            let private_exists = self
                .inner
                .storage
                .vault_root()
                .join(format!("private/{id}.md.enc"))
                .exists();
            if private_exists {
                if !allow_private {
                    return Err(DomainError::AccessDenied(
                        "Private Vault access is disabled".to_owned(),
                    ));
                }
                if !self.is_vault_unlocked() {
                    return Err(DomainError::VaultLocked);
                }
                if let Some(note) = self.inner.vault.get_note(id)? {
                    return Ok(note);
                }
            }
        }
        Err(DomainError::NoteNotFound(key.to_owned()))
    }

    /// Reads the canonical raw `.md` document (YAML frontmatter + body) for a note.
    pub fn read_raw_markdown(&self, id: NoteId, allow_private: bool) -> DomainResult<String> {
        if let Ok(raw) = self.inner.storage.read_public_raw_markdown(id) {
            return Ok(raw);
        }
        let private_exists = self
            .inner
            .storage
            .vault_root()
            .join(format!("private/{id}.md.enc"))
            .exists();
        if private_exists {
            if !allow_private {
                return Err(DomainError::AccessDenied(
                    "Private Vault access is disabled".to_owned(),
                ));
            }
            if !self.is_vault_unlocked() {
                return Err(DomainError::VaultLocked);
            }
            if let Some(raw) = self.inner.vault.read_raw_markdown(id)? {
                return Ok(raw);
            }
        }
        Err(DomainError::NoteNotFound(id.to_string()))
    }

    /// Creates a new public or private note and writes it atomically to disk.
    pub fn create_note(&self, req: CreateNoteRequest) -> DomainResult<Note> {
        self.create_note_inner(req, false)
    }

    /// Creates a new note from a live UI draft, keeping a placeholder `untitled*.md` filename
    /// until the user finishes typing the title so partial keystrokes never freeze a broken slug.
    pub fn create_draft_note(&self, req: CreateNoteRequest) -> DomainResult<Note> {
        self.create_note_inner(req, true)
    }

    fn create_note_inner(
        &self,
        req: CreateNoteRequest,
        defer_filename: bool,
    ) -> DomainResult<Note> {
        if req.private && !self.is_vault_unlocked() {
            return Err(DomainError::VaultLocked);
        }
        let now = now_whole_secs();
        let mut fm = Frontmatter::new(req.title, req.tags, now);
        fm.pinned = req.pinned && !req.done;
        fm.done = req.done;

        let filename = if !req.private && defer_filename {
            self.inner
                .storage
                .allocate_public_filename_in("", req.done, fm.id)?
        } else {
            String::new()
        };

        let mut note = Note {
            frontmatter: fm,
            body: req.content,
            filename,
            kind: if req.private {
                NoteKind::PrivateEnc
            } else {
                NoteKind::PublicMd
            },
            content_hash: [0u8; 32],
        };

        self.persist_note(&mut note)?;
        self.emit(EngineEvent::NoteCreated { id: note.id() });
        Ok(note)
    }

    /// Updates an existing note's title, content, and/or tags with optional optimistic locking.
    ///
    /// Strictly a no-op (does not rewrite disk, bump `updated_at`, or advance HLC) when the
    /// requested fields already match the persisted note!
    pub fn update_note(&self, req: UpdateNoteRequest) -> DomainResult<Note> {
        let _write = self.inner.writes.lock();
        let mut note = self.get_note(req.id)?;
        if let Some(expected) = req.expected_updated_at
            && note.frontmatter.updated_at.timestamp() != expected.timestamp()
        {
            return Err(DomainError::OptimisticLockFailed { id: req.id });
        }
        let mut changed = false;
        if let Some(title) = req.title
            && title != note.frontmatter.title
        {
            note.frontmatter.title = title;
            changed = true;
        }
        if let Some(content) = req.content
            && !canonical_body_eq(&content, &note.body)
        {
            note.body = content;
            changed = true;
        }
        if let Some(tags) = req.tags {
            let normalized = normalize_tags(tags);
            if normalized != note.frontmatter.tags {
                note.frontmatter.tags = normalized;
                changed = true;
            }
        }
        if !changed {
            return Ok(note);
        }
        note.frontmatter.updated_at = now_whole_secs();
        self.persist_edit(&mut note)?;
        Ok(note)
    }

    /// Syncs a public note's filename and folder (`<slug>.md` vs `archive/<slug>.md`) with its
    /// current title and archive state.
    pub fn sync_public_filename(&self, id: NoteId) -> DomainResult<Option<Note>> {
        let _write = self.inner.writes.lock();
        let mut note = self.get_note(id)?;
        if note.is_private() {
            return Ok(None);
        }
        let hlc = self.next_hlc();
        if self.inner.storage.sync_public_filename(&mut note, hlc)? {
            self.emit(EngineEvent::NoteUpdated { id });
            return Ok(Some(note));
        }
        Ok(None)
    }

    /// Renames a public note to match its current title and archive folder cleanly.
    pub fn rename_public_if_untitled(&self, id: NoteId) -> DomainResult<Option<Note>> {
        self.sync_public_filename(id)
    }

    // -------------------------------------------------------------------------
    // Image Attachments (Public content-addressed + Encrypted Private Vault)
    // -------------------------------------------------------------------------

    /// Validates and imports image bytes into `attachments/<hash>.<ext>` (public) or
    /// `private/attachments/<uuid>.enc` (encrypted with the unlocked Vault DEK), returning
    /// the canonical vault-relative Markdown link target.
    pub fn import_attachment_bytes(&self, bytes: &[u8], private: bool) -> DomainResult<String> {
        let hlc = self.next_hlc();
        let rel = if private {
            self.inner
                .vault
                .encrypt_attachment(&self.inner.storage, bytes, hlc)?
        } else {
            self.inner.storage.save_public_attachment(bytes, hlc)?
        };
        self.notify_sync_dirty(None);
        Ok(rel)
    }

    /// Validates file size before reading and imports an on-disk image file into the vault.
    pub fn import_attachment_file(&self, path: &Path, private: bool) -> DomainResult<String> {
        let meta = std::fs::metadata(path).map_err(|e| {
            DomainError::StorageFailure(format!("failed to read {}: {e}", path.display()))
        })?;
        if meta.len() > MAX_ATTACHMENT_BYTES as u64 {
            return Err(DomainError::InvalidInput(format!(
                "Image exceeds the {} MiB attachment limit",
                MAX_ATTACHMENT_BYTES / (1024 * 1024)
            )));
        }
        let bytes = std::fs::read(path).map_err(|e| {
            DomainError::StorageFailure(format!("failed to read {}: {e}", path.display()))
        })?;
        self.import_attachment_bytes(&bytes, private)
    }

    /// Reads (and decrypts in memory when private) a vault-local image attachment referenced
    /// in Markdown. Rejects remote URLs and paths outside `attachments/` or `private/attachments/`.
    pub fn read_attachment(&self, raw_ref: &str) -> DomainResult<AttachmentData> {
        let rel_path = normalize_attachment_ref(raw_ref).ok_or_else(|| {
            DomainError::InvalidInput(format!("unsupported attachment path: {raw_ref}"))
        })?;
        if is_private_attachment_path(&rel_path) {
            let (ext, bytes) = self
                .inner
                .vault
                .decrypt_attachment(&self.inner.storage, &rel_path)?;
            let fmt = AttachmentFormat::from_extension(&ext)
                .or_else(|| AttachmentFormat::detect(&bytes))
                .ok_or_else(|| {
                    DomainError::CorruptCiphertext(format!("unknown decrypted image format: {ext}"))
                })?;
            return Ok(AttachmentData {
                rel_path,
                extension: fmt.extension().to_owned(),
                mime_type: fmt.mime_type().to_owned(),
                bytes,
            });
        }

        let bytes = self.inner.storage.read_raw_relative(&rel_path)?;
        let fmt = AttachmentFormat::detect(&bytes)
            .or_else(|| {
                Path::new(&rel_path)
                    .extension()
                    .and_then(|e| e.to_str())
                    .and_then(AttachmentFormat::from_extension)
            })
            .ok_or_else(|| {
                DomainError::StorageFailure(format!("unrecognized image format in {rel_path}"))
            })?;
        Ok(AttachmentData {
            rel_path,
            extension: fmt.extension().to_owned(),
            mime_type: fmt.mime_type().to_owned(),
            bytes,
        })
    }

    /// Appends Markdown text or checklist lines cleanly to the end of an existing note.
    pub fn append_to_note(&self, id: NoteId, text: &str) -> DomainResult<Note> {
        let _write = self.inner.writes.lock();
        let mut note = self.get_note(id)?;
        if !note.body.is_empty() && !note.body.ends_with('\n') {
            note.body.push('\n');
        }
        note.body.push_str(text);
        if !note.body.ends_with('\n') {
            note.body.push('\n');
        }
        note.frontmatter.updated_at = now_whole_secs();
        self.persist_edit(&mut note)?;
        Ok(note)
    }

    /// Applies a targeted search-and-replace or checklist item toggle patch to a note.
    pub fn patch_note(&self, id: NoteId, patch: NotePatch) -> DomainResult<Note> {
        let _write = self.inner.writes.lock();
        let mut note = self.get_note(id)?;
        match patch {
            NotePatch::ReplaceText {
                find,
                replace,
                replace_all,
            } => {
                if find.is_empty() {
                    return Err(DomainError::InvalidInput(
                        "patch `find` text must not be empty".to_owned(),
                    ));
                }
                if !note.body.contains(&find) {
                    return Err(DomainError::InvalidInput(format!(
                        "substring not found in note {id}"
                    )));
                }
                note.body = if replace_all {
                    note.body.replace(&find, &replace)
                } else {
                    note.body.replacen(&find, &replace, 1)
                };
            }
            NotePatch::ToggleChecklistItem { index } => {
                if !note.toggle_checklist_item(index) {
                    return Err(DomainError::InvalidInput(format!(
                        "checklist item index {index} out of bounds"
                    )));
                }
            }
        }
        note.frontmatter.updated_at = now_whole_secs();
        self.persist_edit(&mut note)?;
        Ok(note)
    }

    /// Toggles the `done` flag on a note. Archiving automatically clears `pinned`.
    pub fn toggle_done(&self, id: NoteId) -> DomainResult<Note> {
        let _write = self.inner.writes.lock();
        let mut note = self.get_note(id)?;
        note.frontmatter.done = !note.frontmatter.done;
        if note.frontmatter.done {
            note.frontmatter.pinned = false;
        }
        note.frontmatter.updated_at = now_whole_secs();
        self.persist_note(&mut note)?;
        self.emit(EngineEvent::NoteUpdated { id: note.id() });
        Ok(note)
    }

    /// Toggles the `pinned` flag on a note. Archived notes cannot be pinned.
    pub fn toggle_pin(&self, id: NoteId) -> DomainResult<Note> {
        let _write = self.inner.writes.lock();
        let mut note = self.get_note(id)?;
        if note.frontmatter.done && !note.frontmatter.pinned {
            return Err(DomainError::InvalidInput(
                "archived notes cannot be pinned".to_owned(),
            ));
        }
        note.frontmatter.pinned = !note.frontmatter.pinned;
        note.frontmatter.updated_at = now_whole_secs();
        self.persist_note(&mut note)?;
        self.emit(EngineEvent::NoteUpdated { id: note.id() });
        Ok(note)
    }

    /// Adds, removes, or replaces normalized tags on a note.
    pub fn set_tags(&self, id: NoteId, op: TagOperation) -> DomainResult<Note> {
        let _write = self.inner.writes.lock();
        let mut note = self.get_note(id)?;
        match op {
            TagOperation::Add { tags } => {
                let mut combined = note.frontmatter.tags.clone();
                combined.extend(tags);
                note.frontmatter.tags = normalize_tags(combined);
            }
            TagOperation::Remove { tags } => {
                let remove_set = normalize_tags(tags);
                note.frontmatter.tags.retain(|t| !remove_set.contains(t));
            }
            TagOperation::Replace { tags } => {
                note.frontmatter.tags = normalize_tags(tags);
            }
        }
        note.frontmatter.updated_at = now_whole_secs();
        self.persist_note(&mut note)?;
        self.emit(EngineEvent::NoteUpdated { id: note.id() });
        Ok(note)
    }

    /// Deletes a note (moves backup to `.aeronote/trash/` and records a sync tombstone).
    pub fn delete_note(&self, id: NoteId) -> DomainResult<()> {
        self.trash_note(id).map(drop)
    }

    pub(crate) fn trash_note(&self, id: NoteId) -> DomainResult<String> {
        let _write = self.inner.writes.lock();
        let hlc = self.next_hlc();
        let key = if self.get_note(id)?.is_private() {
            self.inner
                .vault
                .delete_private_note(&self.inner.storage, id, hlc)?
                .ok_or_else(|| DomainError::NoteNotFound(id.to_string()))?
        } else {
            self.inner.storage.trash_public(id, hlc)?
        };
        self.emit(EngineEvent::NoteDeleted { id });
        Ok(key)
    }

    /// Lists tag frequencies across the requested scope.
    pub fn list_tags(&self, scope: NoteScopeFilter) -> DomainResult<Vec<(String, usize)>> {
        match scope {
            NoteScopeFilter::PublicOnly => self.inner.storage.list_public_tags(),
            NoteScopeFilter::PrivateOnly => self.inner.vault.list_tags(),
            NoteScopeFilter::AllUnlocked => {
                let mut counts: BTreeMap<String, usize> = BTreeMap::new();
                for (tag, c) in self.inner.storage.list_public_tags()? {
                    *counts.entry(tag).or_insert(0) += c;
                }
                if self.is_vault_unlocked() {
                    for (tag, c) in self.inner.vault.list_tags()? {
                        *counts.entry(tag).or_insert(0) += c;
                    }
                }
                let mut list: Vec<(String, usize)> = counts.into_iter().collect();
                list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                Ok(list)
            }
        }
    }

    /// Lists all unresolved merge conflict pairs (public + unlocked private).
    pub fn list_conflicts(&self) -> DomainResult<Vec<ConflictRecord>> {
        let mut records = self.inner.storage.list_public_conflicts()?;
        if !self.agent_write || self.is_mcp_private_vault_access_allowed() {
            records.extend(self.inner.vault.list_conflicts());
        }
        records.sort_by(|a, b| {
            b.detected_at
                .cmp(&a.detected_at)
                .then_with(|| a.conflict_note_id.cmp(&b.conflict_note_id))
        });
        Ok(records)
    }

    /// Returns `true` if `note_id` currently has one or more unresolved conflict copies.
    pub fn has_conflicts(&self, note_id: NoteId) -> DomainResult<bool> {
        Ok(self
            .list_conflicts()?
            .iter()
            .any(|c| c.original_note_id == note_id))
    }

    /// Builds an N-way inline conflict view for `note_id` across all of its unresolved conflict copies.
    pub fn inline_conflict_view(
        &self,
        note_id: NoteId,
    ) -> DomainResult<aeronote_sync::InlineConflictView> {
        let _write = self.inner.writes.lock();
        let primary = self.get_note(note_id)?;
        let mut records: Vec<ConflictRecord> = self
            .list_conflicts()?
            .into_iter()
            .filter(|c| c.original_note_id == note_id)
            .collect();
        // Order copies deterministically (oldest detected first, tie-broken by NoteId).
        records.sort_by(|a, b| {
            a.detected_at
                .cmp(&b.detected_at)
                .then_with(|| a.conflict_note_id.cmp(&b.conflict_note_id))
        });

        let local_name = self
            .device_identity()
            .map_or_else(|_| String::new(), |d| d.device_name);
        let local_slug = slugify_title(&local_name);
        let paired_peers = self.paired_peers().unwrap_or_default();

        // If any conflict copy carries this device's own slug, it means a remote peer had a newer
        // HLC and took over the primary note while preserving this device's older edit in the copy.
        let self_is_in_copy = records.iter().any(|rec| {
            rec.peer_name
                .as_deref()
                .is_some_and(|p| !local_slug.is_empty() && slugify_title(p) == local_slug)
        });

        let primary_label = if self_is_in_copy {
            if paired_peers.len() == 1 {
                paired_peers[0].name.clone()
            } else {
                "Other device".to_owned()
            }
        } else {
            "This device".to_owned()
        };

        let mut loaded_copies: Vec<(Note, String)> = Vec::new();
        for rec in &records {
            let copy_note = self.get_note(rec.conflict_note_id)?;
            if copy_note.frontmatter.conflict_of != Some(note_id) || copy_note.kind != primary.kind
            {
                return Err(DomainError::OptimisticLockFailed { id: note_id });
            }
            let label =
                resolve_conflict_copy_label(rec.peer_name.as_deref(), &local_slug, &paired_peers);
            loaded_copies.push((copy_note, label));
        }

        let copy_refs: Vec<(&Note, String)> = loaded_copies
            .iter()
            .map(|(note, label)| (note, label.clone()))
            .collect();
        Ok(aeronote_sync::build_inline_conflict_view(
            &primary,
            &primary_label,
            &copy_refs,
        ))
    }

    /// Commits a merged conflict resolution after verifying that the primary note and
    /// all reviewed conflict copies still match `revision`.
    pub fn resolve_note_conflicts(
        &self,
        note_id: NoteId,
        revision: &str,
        merged_content: String,
    ) -> DomainResult<Note> {
        let _write = self.inner.writes.lock();
        let current = self.inline_conflict_view(note_id)?;
        if current.conflict_note_ids.is_empty() || current.revision != revision {
            return Err(DomainError::OptimisticLockFailed { id: note_id });
        }
        let mut primary = self.get_note(note_id)?;
        primary.body = merged_content;
        self.finish_merge(&mut primary, &current.conflict_note_ids, true)?;
        Ok(primary)
    }

    fn finish_merge(
        &self,
        primary: &mut Note,
        conflict_ids: &[NoteId],
        save_body: bool,
    ) -> DomainResult<()> {
        let mut tags = primary.frontmatter.tags.clone();
        for &id in conflict_ids {
            tags.extend(self.get_note(id)?.frontmatter.tags);
        }
        let tags = normalize_tags(tags);
        if save_body || primary.frontmatter.tags != tags {
            primary.frontmatter.tags = tags;
            primary.frontmatter.updated_at = now_whole_secs();
            self.persist_note(primary)?;
        }
        self.emit(EngineEvent::NoteUpdated { id: primary.id() });
        for &conflict_note_id in conflict_ids {
            self.delete_note(conflict_note_id)?;
            self.emit(EngineEvent::ConflictResolved { conflict_note_id });
        }
        Ok(())
    }

    /// Retires conflict copies whose body already matches `primary` (after normalizing line
    /// endings), merging their tags without touching unread or differing copies.
    fn reconcile_matches(
        &self,
        primary: &mut Note,
        records: &[ConflictRecord],
    ) -> DomainResult<()> {
        let primary_body = primary.body.replace("\r\n", "\n");
        let primary_body = primary_body.trim_end_matches('\n');
        let mut matched = Vec::new();
        for record in records
            .iter()
            .filter(|r| r.original_note_id == primary.id())
        {
            let copy = self.get_note(record.conflict_note_id)?;
            let copy_body = copy.body.replace("\r\n", "\n");
            if copy.kind == primary.kind
                && copy.frontmatter.conflict_of == Some(primary.id())
                && copy_body.trim_end_matches('\n') == primary_body
            {
                matched.push(copy.id());
            }
        }
        if !matched.is_empty() {
            self.finish_merge(primary, &matched, false)?;
        }
        Ok(())
    }

    pub(crate) fn reconcile_conflicts(&self) {
        let _write = self.inner.writes.lock();
        let Ok(records) = self.list_conflicts() else {
            return;
        };
        let mut seen = std::collections::HashSet::new();
        for r in &records {
            if seen.insert(r.original_note_id)
                && let Ok(mut note) = self.get_note(r.original_note_id)
                && let Err(e) = self.reconcile_matches(&mut note, &records)
            {
                warn!("Conflict cleanup failed: {e}");
            }
        }
    }

    fn persist_edit(&self, note: &mut Note) -> DomainResult<()> {
        self.persist_note(note)?;
        if let Ok(records) = self.list_conflicts()
            && let Err(err) = self.reconcile_matches(note, &records)
        {
            warn!("Conflict cleanup failed: {err}");
        }
        self.emit(EngineEvent::NoteUpdated { id: note.id() });
        Ok(())
    }

    /// Computes a diff-only comparison and non-duplicating merge draft for a conflict copy.
    pub fn diff_conflict(
        &self,
        conflict_note_id: NoteId,
    ) -> DomainResult<aeronote_sync::ConflictDiff> {
        let conflict_note = self.get_note(conflict_note_id)?;
        let Some(original_id) = conflict_note.frontmatter.conflict_of else {
            return Err(DomainError::InvalidInput(format!(
                "note {conflict_note_id} is not a conflict copy"
            )));
        };
        match self.get_note(original_id) {
            Ok(original) => Ok(aeronote_sync::diff_notes(&original, &conflict_note)),
            Err(DomainError::NoteNotFound(_)) => {
                let empty = Note {
                    frontmatter: Frontmatter::new(
                        String::new(),
                        Vec::new(),
                        conflict_note.frontmatter.created_at,
                    ),
                    body: String::new(),
                    filename: String::new(),
                    kind: conflict_note.kind,
                    content_hash: [0u8; 32],
                };
                Ok(aeronote_sync::diff_notes(&empty, &conflict_note))
            }
            Err(err) => Err(err),
        }
    }

    /// Resolves a LAN merge conflict copy using `KeepLocal`, `KeepRemote`, `KeepBoth`, or `Merged`.
    pub fn resolve_conflict(
        &self,
        conflict_note_id: NoteId,
        resolution: ConflictResolution,
    ) -> DomainResult<Option<Note>> {
        let _write = self.inner.writes.lock();
        let mut conflict_note = self.get_note(conflict_note_id)?;
        let Some(original_id) = conflict_note.frontmatter.conflict_of else {
            return Err(DomainError::InvalidInput(format!(
                "note {conflict_note_id} is not a conflict copy"
            )));
        };

        // A missing original is an edit-vs-delete conflict. An inaccessible or mismatched
        // original must never be treated as deleted or replaced with a different scope.
        let original = match self.get_note(original_id) {
            Ok(note) if note.kind == conflict_note.kind => Some(note),
            Ok(_) => return Err(DomainError::OptimisticLockFailed { id: original_id }),
            Err(DomainError::NoteNotFound(_)) => None,
            Err(err) => return Err(err),
        };
        let result = match resolution {
            ConflictResolution::KeepLocal => {
                self.delete_note(conflict_note_id)?;
                original
            }
            ConflictResolution::KeepRemote => {
                if let Some(mut original) = original {
                    original.frontmatter.title = conflict_note.frontmatter.title;
                    original.frontmatter.tags = conflict_note.frontmatter.tags;
                    original.frontmatter.done = conflict_note.frontmatter.done;
                    original.frontmatter.pinned = conflict_note.frontmatter.pinned;
                    original.body = conflict_note.body;
                    original.frontmatter.updated_at = now_whole_secs();
                    self.persist_note(&mut original)?;
                    self.delete_note(conflict_note_id)?;
                    self.emit(EngineEvent::NoteUpdated { id: original_id });
                    Some(original)
                } else {
                    // Original was deleted (edit-vs-delete conflict): promote conflict copy!
                    conflict_note.frontmatter.conflict_of = None;
                    conflict_note.frontmatter.updated_at = now_whole_secs();
                    self.persist_note(&mut conflict_note)?;
                    self.emit(EngineEvent::NoteUpdated {
                        id: conflict_note_id,
                    });
                    Some(conflict_note)
                }
            }
            ConflictResolution::KeepBoth => {
                conflict_note.frontmatter.conflict_of = None;
                conflict_note.frontmatter.updated_at = now_whole_secs();
                self.persist_note(&mut conflict_note)?;
                self.emit(EngineEvent::NoteUpdated {
                    id: conflict_note_id,
                });
                Some(conflict_note)
            }
            ConflictResolution::Merged { title, content } => {
                let mut original =
                    original.ok_or_else(|| DomainError::NoteNotFound(original_id.to_string()))?;
                if let Some(new_title) = title {
                    original.frontmatter.title = new_title;
                }
                let mut combined_tags = original.frontmatter.tags.clone();
                combined_tags.extend(conflict_note.frontmatter.tags);
                original.frontmatter.tags = normalize_tags(combined_tags);
                original.body = content;
                original.frontmatter.updated_at = now_whole_secs();
                self.persist_note(&mut original)?;
                self.delete_note(conflict_note_id)?;
                self.emit(EngineEvent::NoteUpdated { id: original_id });
                Some(original)
            }
        };

        self.emit(EngineEvent::ConflictResolved { conflict_note_id });
        Ok(result)
    }

    /// Returns aggregate vault statistics (note counts, conflicts, tag frequencies).
    pub fn vault_stats(&self) -> DomainResult<VaultStats> {
        let (active_count, done_count, pinned_count, conflict_count) =
            self.inner.storage.public_counts()?;
        let private_count = self.inner.storage.count_private_files()?;
        let tag_counts = self.inner.storage.list_public_tags()?;
        Ok(VaultStats {
            vault_path: self.vault_path().display().to_string(),
            active_count,
            done_count,
            pinned_count,
            private_count,
            conflict_count,
            tag_counts,
        })
    }

    /// Returns all sync metadata entries from `.aeronote/index.db`.
    pub fn list_sync_entries(&self) -> DomainResult<Vec<SyncEntry>> {
        self.inner.storage.list_sync_entries()
    }

    // -------------------------------------------------------------------------
    // Internal helpers & background tasks
    // -------------------------------------------------------------------------

    /// Scope provenance to this handle so concurrent UI saves keep their own origin.
    #[must_use]
    pub fn for_agent(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            agent_write: true,
        }
    }

    pub(crate) fn persist_note(&self, note: &mut Note) -> DomainResult<()> {
        let _write = self.inner.writes.lock();
        if self.agent_write {
            note.frontmatter
                .extra
                .retain(|(key, _)| key != "aeronote_agent");
            note.frontmatter.extra.push((
                "aeronote_agent".into(),
                aeronote_domain::MetadataValue::Bool(true),
            ));
        }
        let hlc = self.next_hlc();
        if note.is_private() {
            self.inner
                .vault
                .save_private_note(&self.inner.storage, note, hlc)
        } else {
            self.inner.storage.save_public(note, hlc)
        }
    }

    fn spawn_watcher(&self, shutdown_rx: tokio::sync::watch::Receiver<bool>) -> DomainResult<()> {
        let (watcher, rx) = self.inner.storage.start_watcher()?;
        if let Ok(mut slot) = self.inner.watcher.lock() {
            *slot = Some(watcher);
        }

        let engine = self.clone();
        tokio::task::spawn_blocking(move || {
            loop {
                if *shutdown_rx.borrow() {
                    break;
                }
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(WatchEvent::FileChanged(path)) => {
                        engine.handle_watched_change(&path);
                    }
                    Ok(WatchEvent::FileRemoved(path)) => {
                        engine.handle_watched_removal(&path);
                    }
                    Ok(WatchEvent::RescanRequired) => {
                        if let Err(err) = engine.rebuild_index() {
                            warn!("watcher rescan rebuild failed: {err}");
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if shutdown_rx.has_changed().unwrap_or(false) && *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        Ok(())
    }

    fn handle_watched_change(&self, path: &Path) {
        let _write = self.inner.writes.lock();
        if let Some(rel) = self.inner.storage.relative_vault_path(path) {
            if is_public_attachment_path(&rel) || is_private_attachment_path(&rel) {
                let hlc = self.next_hlc();
                if let Ok(Some(id)) = self.inner.storage.ingest_attachment_file(path, hlc) {
                    self.emit(EngineEvent::ExternalChangeReloaded { id });
                }
                return;
            }
            if rel.starts_with("private/") {
                if let Err(err) = self.inner.vault.reload_if_unlocked(&self.inner.storage) {
                    warn!("failed to reload private vault on external change: {err}");
                }
                if let Some(stem) = rel
                    .strip_prefix("private/")
                    .and_then(|n| n.strip_suffix(".md.enc"))
                    && let Ok(id) = stem.parse::<NoteId>()
                {
                    self.emit(EngineEvent::ExternalChangeReloaded { id });
                }
                return;
            }
        }

        let hlc = self.next_hlc();
        match self.inner.storage.ingest_public_file(path, hlc) {
            Ok(note) => {
                self.reconcile_conflicts();
                debug!("reloaded external edit to {}", note.filename);
                self.emit(EngineEvent::ExternalChangeReloaded { id: note.id() });
            }
            Err(err) => {
                warn!(
                    "failed to ingest externally edited {}: {err}",
                    path.display()
                );
            }
        }
    }

    fn handle_watched_removal(&self, path: &Path) {
        let _write = self.inner.writes.lock();
        let is_attachment = self
            .inner
            .storage
            .relative_vault_path(path)
            .is_some_and(|rel| is_public_attachment_path(&rel) || is_private_attachment_path(&rel));
        let hlc = self.next_hlc();
        match self.inner.storage.handle_external_removal(path, hlc) {
            Ok(Some(id)) => {
                if is_attachment {
                    self.notify_sync_dirty(None);
                } else {
                    self.emit(EngineEvent::NoteDeleted { id });
                }
            }
            Ok(None) => {}
            Err(err) => {
                warn!(
                    "failed to process external removal {}: {err}",
                    path.display()
                );
            }
        }
    }

    fn spawn_auto_lock_watchdog(&self, mut shutdown_rx: tokio::sync::watch::Receiver<bool>) {
        let engine = self.clone();
        tokio::spawn(async move {
            let mut cleanup = tokio::time::interval(Duration::from_secs(3600));
            cleanup.tick().await;
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            loop {
                tokio::select! {
                    _ = cleanup.tick() => { if let Err(e)=engine.clean_trash(){warn!("Trash cleanup: {e}");} }
                    _ = interval.tick() => {
                        if let Ok(settings) = engine.settings()
                            && engine.inner.vault.is_expired(settings.auto_lock_minutes)
                        {
                            let _ = engine.lock_vault();
                        }
                    }
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                }
            }
        });
    }
}

fn current_unix_ms() -> u64 {
    u64::try_from(Utc::now().timestamp_millis()).unwrap_or(0)
}

fn resolve_conflict_copy_label(
    raw_peer: Option<&str>,
    local_slug: &str,
    paired_peers: &[PairedPeerRecord],
) -> String {
    let Some(raw) = raw_peer.map(str::trim).filter(|s| !s.is_empty()) else {
        return "Other device".to_owned();
    };
    let peer_slug = slugify_title(raw);
    if !local_slug.is_empty() && peer_slug == local_slug {
        return "This device".to_owned();
    }
    if let Some(matched) = paired_peers
        .iter()
        .find(|p| !p.name.trim().is_empty() && slugify_title(&p.name) == peer_slug)
    {
        return matched.name.clone();
    }
    // Fall back to a readable label if the peer was unpaired later (e.g. "pixel-9" -> "Pixel 9").
    if raw.contains('-') && !raw.contains(' ') {
        raw.split('-')
            .filter(|part| !part.is_empty())
            .map(|part| {
                let mut chars = part.chars();
                match chars.next() {
                    Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        raw.to_owned()
    }
}

/// Returns `true` when two note bodies serialize to identical Markdown (ignoring a single
/// canonical POSIX trailing newline appended by `serialize_markdown`).
fn canonical_body_eq(a: &str, b: &str) -> bool {
    fn normalize(s: &str) -> &str {
        if s.is_empty() {
            ""
        } else {
            s.strip_suffix('\n').unwrap_or(s)
        }
    }
    normalize(a) == normalize(b)
}

/// Returns the current UTC timestamp truncated to whole seconds so in-memory
/// frontmatter matches RFC3339 on-disk YAML serialization exactly.
pub(crate) fn now_whole_secs() -> DateTime<Utc> {
    let now = Utc::now();
    DateTime::from_timestamp(now.timestamp(), 0).unwrap_or(now)
}

fn sort_summaries(items: &mut [NoteSummary], sort: NoteSort) {
    match sort {
        NoteSort::PinnedThenUpdatedDesc => {
            items.sort_by(|a, b| {
                b.pinned
                    .cmp(&a.pinned)
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        NoteSort::UpdatedDesc => {
            items.sort_by(|a, b| {
                b.updated_at
                    .cmp(&a.updated_at)
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        NoteSort::CreatedDesc => {
            items.sort_by(|a, b| {
                b.created_at
                    .cmp(&a.created_at)
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        NoteSort::TitleAsc => {
            items.sort_by(|a, b| {
                a.title
                    .to_lowercase()
                    .cmp(&b.title.to_lowercase())
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
    }
}
