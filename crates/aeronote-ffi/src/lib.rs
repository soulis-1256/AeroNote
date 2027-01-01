//! `UniFFI` async FFI bindings exposing `AeroNoteEngine` to the native Android app.
//!
//! All storage, SQLite FTS5 indexing, Argon2id/XChaCha20-Poly1305 Private Vault encryption,
//! and pure-LAN `iroh` + mDNS + SPAKE2 sync execute exclusively inside this Rust core.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use aeronote_app::{
    AeroNoteEngine, AppSettings, CreateNoteRequest, EngineOptions, NotePatch, TagOperation,
    ThemeMode, UpdateNoteRequest,
};
use aeronote_crypto::VaultDek;
use aeronote_domain::{
    ChecklistItem, ConflictRecord, ConflictResolution, DeviceKind, DomainError, EngineEvent, Note,
    NoteFilter, NoteId, NoteScopeFilter, NoteSort, NoteSummary, PeerId, PeerInfo, SyncState,
};
use aeronote_sync::{
    ConflictBlockChoice, ConflictDiff, ConflictDiffBlock, ConflictFieldDiff, InlineConflictSegment,
    InlineConflictVariant, InlineConflictView, SyncRoundSummary,
};
use tokio::sync::{Mutex as AsyncMutex, broadcast};
use zeroize::Zeroize;

pub use aeronote_app::domain::DOMAIN_VERSION;

uniffi::setup_scaffolding!();

/// Error type bridged cleanly to Kotlin exceptions via `UniFFI`.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FfiError {
    #[error("Note not found: {reason}")]
    NoteNotFound { reason: String },
    #[error("Private Vault is locked")]
    VaultLocked,
    #[error("Private Vault is not initialized")]
    VaultNotInitialized,
    #[error("Invalid PIN or authentication failed: {reason}")]
    InvalidCredentials { reason: String },
    #[error("Validation error: {reason}")]
    InvalidInput { reason: String },
    #[error("LAN sync error: {reason}")]
    SyncFailed { reason: String },
    #[error("Storage error: {reason}")]
    StorageFailed { reason: String },
    #[error("{reason}")]
    Internal { reason: String },
}

impl From<DomainError> for FfiError {
    fn from(err: DomainError) -> Self {
        match err {
            DomainError::NoteNotFound(reason) => Self::NoteNotFound { reason },
            DomainError::VaultLocked => Self::VaultLocked,
            DomainError::VaultNotInitialized => Self::VaultNotInitialized,
            DomainError::InvalidPin => Self::InvalidCredentials {
                reason: "Incorrect PIN".to_owned(),
            },
            DomainError::InvalidInput(reason) | DomainError::InvalidNoteId(reason) => {
                Self::InvalidInput { reason }
            }
            DomainError::SyncFailure(reason) | DomainError::PeerUnreachable(reason) => {
                Self::SyncFailed { reason }
            }
            DomainError::StorageFailure(reason) | DomainError::CorruptCiphertext(reason) => {
                Self::StorageFailed { reason }
            }
            other => Self::Internal {
                reason: other.to_string(),
            },
        }
    }
}

/// Scope selector for listing notes or tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNoteScope {
    PublicOnly,
    PrivateOnly,
    All,
}

impl From<FfiNoteScope> for NoteScopeFilter {
    fn from(scope: FfiNoteScope) -> Self {
        match scope {
            FfiNoteScope::PublicOnly => Self::PublicOnly,
            FfiNoteScope::PrivateOnly => Self::PrivateOnly,
            FfiNoteScope::All => Self::AllUnlocked,
        }
    }
}

/// Device form factor advertised over mDNS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDeviceKind {
    Desktop,
    Mobile,
}

impl From<DeviceKind> for FfiDeviceKind {
    fn from(kind: DeviceKind) -> Self {
        match kind {
            DeviceKind::Desktop => Self::Desktop,
            DeviceKind::Mobile => Self::Mobile,
        }
    }
}

/// Query filter passed from Android UI to `list_notes`.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiNoteFilter {
    pub scope: FfiNoteScope,
    pub done: Option<bool>,
    pub tag: Option<String>,
    pub query: Option<String>,
}

/// Single checklist item preview embedded on note cards.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiChecklistItem {
    pub index: u32,
    pub checked: bool,
    pub label: String,
}

/// Lightweight note card model rendered in lists.
#[derive(Debug, Clone, uniffi::Record)]
#[allow(clippy::struct_excessive_bools)]
pub struct FfiNoteSummary {
    pub agent_written: bool,
    pub id: String,
    pub title: String,
    pub filename: String,
    pub is_private: bool,
    pub done: bool,
    pub pinned: bool,
    pub tags: Vec<String>,
    pub created_at_epoch_ms: i64,
    pub updated_at_epoch_ms: i64,
    pub preview: String,
    pub task_done: u32,
    pub task_total: u32,
    pub task_previews: Vec<FfiChecklistItem>,
    pub color_index: u8,
    pub conflict_of: Option<String>,
    pub has_conflict: bool,
}

impl From<NoteSummary> for FfiNoteSummary {
    fn from(s: NoteSummary) -> Self {
        let task_previews = s
            .task_previews
            .into_iter()
            .enumerate()
            .map(|(idx, item)| to_ffi_checklist_item(idx, item))
            .collect();
        Self {
            agent_written: s.agent_written,
            id: s.id.to_string(),
            title: s.title,
            filename: s.filename,
            is_private: s.kind.is_private(),
            done: s.done,
            pinned: s.pinned,
            tags: s.tags,
            created_at_epoch_ms: s.created_at.timestamp_millis(),
            updated_at_epoch_ms: s.updated_at.timestamp_millis(),
            preview: s.preview,
            task_done: u32::try_from(s.task_done).unwrap_or(u32::MAX),
            task_total: u32::try_from(s.task_total).unwrap_or(u32::MAX),
            task_previews,
            color_index: s.color_index,
            conflict_of: s.conflict_of.map(|id| id.to_string()),
            has_conflict: s.has_conflict,
        }
    }
}

/// Full Markdown note model rendered in the Android editor.
#[derive(Debug, Clone, uniffi::Record)]
#[allow(clippy::struct_excessive_bools)]
pub struct FfiNote {
    pub id: String,
    pub title: String,
    pub body: String,
    pub filename: String,
    pub is_private: bool,
    pub done: bool,
    pub pinned: bool,
    pub tags: Vec<String>,
    pub created_at_epoch_ms: i64,
    pub updated_at_epoch_ms: i64,
    pub color_index: u8,
    pub word_count: u32,
    pub reading_time_minutes: u32,
    pub conflict_of: Option<String>,
    pub has_conflict: bool,
}

impl From<Note> for FfiNote {
    fn from(n: Note) -> Self {
        let word_count = u32::try_from(n.word_count()).unwrap_or(u32::MAX);
        let reading_time_minutes = u32::try_from(n.reading_time_minutes()).unwrap_or(u32::MAX);
        let color_index = n.color_index();
        let is_private = n.is_private();
        Self {
            id: n.frontmatter.id.to_string(),
            title: n.frontmatter.title,
            body: n.body,
            filename: n.filename,
            is_private,
            done: n.frontmatter.done,
            pinned: n.frontmatter.pinned,
            tags: n.frontmatter.tags,
            created_at_epoch_ms: n.frontmatter.created_at.timestamp_millis(),
            updated_at_epoch_ms: n.frontmatter.updated_at.timestamp_millis(),
            color_index,
            word_count,
            reading_time_minutes,
            conflict_of: n.frontmatter.conflict_of.map(|id| id.to_string()),
            has_conflict: false,
        }
    }
}

/// Decoded vault image attachment returned to Android Compose previews.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiAttachment {
    pub rel_path: String,
    pub extension: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// Tag name paired with its note count.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiTagCount {
    pub tag: String,
    pub count: u32,
}

/// Snapshot of Private Vault initialization and lock state.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiVaultStatus {
    pub initialized: bool,
    pub unlocked: bool,
    pub remaining_secs: Option<u64>,
    pub auto_lock_minutes: u32,
}

/// Local device identity shown in Settings and LAN Sync.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiLocalDevice {
    pub peer_id: String,
    pub short_peer_id: String,
    pub device_name: String,
    pub device_kind: FfiDeviceKind,
    pub local_ip: Option<String>,
}

/// Discovered or paired LAN peer record.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiPeerInfo {
    pub id: String,
    pub short_id: String,
    pub name: String,
    pub device_kind: FfiDeviceKind,
    pub paired: bool,
    pub online: bool,
    pub local_ip: Option<String>,
    pub paired_at_epoch_ms: Option<i64>,
    pub last_synced_at_epoch_ms: Option<i64>,
}

impl From<PeerInfo> for FfiPeerInfo {
    fn from(p: PeerInfo) -> Self {
        let short_id = p.id.short_fingerprint();
        Self {
            id: p.id.as_str().to_owned(),
            short_id,
            name: p.name,
            device_kind: p.device_kind.into(),
            paired: p.paired,
            online: p.online,
            local_ip: p.local_ip,
            paired_at_epoch_ms: p.paired_at.map(|ts| ts.timestamp_millis()),
            last_synced_at_epoch_ms: p.last_synced_at.map(|ts| ts.timestamp_millis()),
        }
    }
}

/// Current LAN sync engine state.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum FfiSyncState {
    Idle,
    Syncing { peer_name: Option<String> },
    Completed { synced_at_epoch_ms: i64 },
    Error { message: String },
}

impl From<SyncState> for FfiSyncState {
    fn from(state: SyncState) -> Self {
        match state {
            SyncState::Idle => Self::Idle,
            SyncState::Syncing { peer_name } => Self::Syncing { peer_name },
            SyncState::Completed { synced_at } => Self::Completed {
                synced_at_epoch_ms: synced_at.timestamp_millis(),
            },
            SyncState::Error { message } => Self::Error { message },
        }
    }
}

/// Active QR pairing session rendered natively in Compose.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiQrPairing {
    pub uri: String,
    pub matrix_size: u32,
    pub modules: Vec<bool>,
    pub remaining_secs: u64,
}

/// Active 6-digit SPAKE2 PIN pairing session.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiPinPairing {
    pub pin: String,
    pub remaining_secs: u64,
}

/// Summary returned after syncing with a peer.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSyncReport {
    pub peer_id: String,
    pub files_pulled: u32,
    pub files_pushed: u32,
    pub clean_merges: u32,
    pub conflicts_created: u32,
    pub deletes_applied: u32,
}

impl From<SyncRoundSummary> for FfiSyncReport {
    fn from(s: SyncRoundSummary) -> Self {
        Self {
            peer_id: s.peer_id,
            files_pulled: u32::try_from(s.files_pulled).unwrap_or(u32::MAX),
            files_pushed: u32::try_from(s.files_pushed).unwrap_or(u32::MAX),
            clean_merges: u32::try_from(s.clean_merges).unwrap_or(u32::MAX),
            conflicts_created: u32::try_from(s.conflicts_created).unwrap_or(u32::MAX),
            deletes_applied: u32::try_from(s.deletes_applied).unwrap_or(u32::MAX),
        }
    }
}

/// Active sync merge conflict record.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiConflictRecord {
    pub conflict_note_id: String,
    pub original_note_id: String,
    pub original_filename: String,
    pub conflict_filename: String,
    pub is_private: bool,
    pub peer_name: Option<String>,
    pub detected_at_epoch_ms: i64,
}

impl From<ConflictRecord> for FfiConflictRecord {
    fn from(c: ConflictRecord) -> Self {
        Self {
            conflict_note_id: c.conflict_note_id.to_string(),
            original_note_id: c.original_note_id.to_string(),
            original_filename: c.original_filename,
            conflict_filename: c.conflict_filename,
            is_private: c.kind.is_private(),
            peer_name: c.peer_name,
            detected_at_epoch_ms: c.detected_at.timestamp_millis(),
        }
    }
}

/// Per-block choice when assembling a resolved conflict note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiConflictBlockChoice {
    Current,
    Other,
    Both,
}

impl From<FfiConflictBlockChoice> for ConflictBlockChoice {
    fn from(c: FfiConflictBlockChoice) -> Self {
        match c {
            FfiConflictBlockChoice::Current => Self::Current,
            FfiConflictBlockChoice::Other => Self::Other,
            FfiConflictBlockChoice::Both => Self::Both,
        }
    }
}

/// One differing body region selectable as Current, Other, or Both.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiConflictDiffBlock {
    pub line_number: u32,
    pub context_before: Option<String>,
    pub context_after: Option<String>,
    pub current_lines: Vec<String>,
    pub other_lines: Vec<String>,
}

impl From<ConflictDiffBlock> for FfiConflictDiffBlock {
    fn from(b: ConflictDiffBlock) -> Self {
        Self {
            line_number: b.line_number,
            context_before: b.context_before,
            context_after: b.context_after,
            current_lines: b.current_lines,
            other_lines: b.other_lines,
        }
    }
}

/// Difference in a non-body metadata field between current and conflict copy.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiConflictFieldDiff {
    pub field: String,
    pub current_value: String,
    pub other_value: String,
}

impl From<ConflictFieldDiff> for FfiConflictFieldDiff {
    fn from(f: ConflictFieldDiff) -> Self {
        Self {
            field: f.field,
            current_value: f.current_value,
            other_value: f.other_value,
        }
    }
}

/// Structured per-block A/B diff and non-duplicating merge draft for a sync conflict.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiConflictDiff {
    pub current_updated_at_epoch_ms: i64,
    pub other_updated_at_epoch_ms: i64,
    pub field_diffs: Vec<FfiConflictFieldDiff>,
    pub blocks: Vec<FfiConflictDiffBlock>,
    pub unchanged_segments: Vec<Vec<String>>,
    pub suggested_merge: String,
    pub other_label: String,
}

impl FfiConflictDiff {
    fn from_diff(diff: ConflictDiff, other_label: String) -> Self {
        Self {
            current_updated_at_epoch_ms: diff.current_updated_at.timestamp_millis(),
            other_updated_at_epoch_ms: diff.other_updated_at.timestamp_millis(),
            field_diffs: diff.field_diffs.into_iter().map(Into::into).collect(),
            blocks: diff.blocks.into_iter().map(Into::into).collect(),
            unchanged_segments: diff.unchanged_segments,
            suggested_merge: diff.suggested_merge,
            other_label,
        }
    }
}

/// Pure helper assembling a merged note body from per-block selections.
#[uniffi::export]
pub fn assemble_conflict_merge(
    diff: FfiConflictDiff,
    choices: Vec<FfiConflictBlockChoice>,
) -> String {
    let rust_diff = ConflictDiff {
        current_updated_at: chrono::DateTime::from_timestamp_millis(
            diff.current_updated_at_epoch_ms,
        )
        .unwrap_or_default(),
        other_updated_at: chrono::DateTime::from_timestamp_millis(diff.other_updated_at_epoch_ms)
            .unwrap_or_default(),
        field_diffs: Vec::new(),
        blocks: diff
            .blocks
            .into_iter()
            .map(|b| ConflictDiffBlock {
                line_number: b.line_number,
                context_before: b.context_before,
                context_after: b.context_after,
                current_lines: b.current_lines,
                other_lines: b.other_lines,
            })
            .collect(),
        unchanged_segments: diff.unchanged_segments,
        suggested_merge: diff.suggested_merge,
    };
    let rust_choices: Vec<ConflictBlockChoice> = choices.into_iter().map(Into::into).collect();
    rust_diff.assemble_merge(&rust_choices)
}

/// One device's variant of a conflicting section inside the inline conflict resolver.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiInlineConflictVariant {
    pub device_index: u32,
    pub device_label: String,
    pub lines: Vec<String>,
    pub default_selected: bool,
}

impl From<InlineConflictVariant> for FfiInlineConflictVariant {
    fn from(v: InlineConflictVariant) -> Self {
        Self {
            device_index: v.device_index,
            device_label: v.device_label,
            lines: v.lines,
            default_selected: v.default_selected,
        }
    }
}

/// Ordered segment inside the inline conflict resolver.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum FfiInlineConflictSegment {
    Unchanged {
        markdown: String,
    },
    Conflict {
        group_index: u32,
        variants: Vec<FfiInlineConflictVariant>,
    },
}

impl From<InlineConflictSegment> for FfiInlineConflictSegment {
    fn from(s: InlineConflictSegment) -> Self {
        match s {
            InlineConflictSegment::Unchanged { markdown } => Self::Unchanged { markdown },
            InlineConflictSegment::Conflict {
                group_index,
                variants,
            } => Self::Conflict {
                group_index,
                variants: variants.into_iter().map(Into::into).collect(),
            },
        }
    }
}

/// Single or bulk note action supported by `apply_note_action`.
#[derive(Debug, uniffi::Enum)]
pub enum FfiNoteAction {
    Archive,
    Unarchive,
    Trash,
    EmptyArchive,
}

/// Opaque in-memory undo token returned by `apply_note_action`.
#[derive(Debug, uniffi::Object)]
pub struct FfiUndo(aeronote_app::ActionReceipt);

/// Summary and undo handle returned after applying a note action.
#[derive(Debug, uniffi::Record)]
pub struct FfiActionResult {
    pub count: u64,
    pub skipped: u64,
    pub undo: Arc<FfiUndo>,
}

/// Complete N-way inline conflict view for a single note and all of its unresolved conflict copies.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiInlineConflictView {
    pub revision: String,
    pub note_id: String,
    pub conflict_note_ids: Vec<String>,
    pub segments: Vec<FfiInlineConflictSegment>,
}

impl From<InlineConflictView> for FfiInlineConflictView {
    fn from(v: InlineConflictView) -> Self {
        Self {
            note_id: v.note_id.to_string(),
            revision: v.revision,
            conflict_note_ids: v
                .conflict_note_ids
                .into_iter()
                .map(|id| id.to_string())
                .collect(),
            segments: v.segments.into_iter().map(Into::into).collect(),
        }
    }
}

/// Pure helper assembling the resolved Markdown body from per-group checkbox selections.
#[must_use]
#[uniffi::export]
pub fn assemble_inline_conflict(view: FfiInlineConflictView, selections: Vec<Vec<bool>>) -> String {
    let rust_view = InlineConflictView {
        note_id: view.note_id.parse().unwrap_or_else(|_| NoteId::new_v7()),
        revision: view.revision,
        conflict_note_ids: Vec::new(),
        segments: view
            .segments
            .into_iter()
            .map(|seg| match seg {
                FfiInlineConflictSegment::Unchanged { markdown } => {
                    InlineConflictSegment::Unchanged { markdown }
                }
                FfiInlineConflictSegment::Conflict {
                    group_index,
                    variants,
                } => InlineConflictSegment::Conflict {
                    group_index,
                    variants: variants
                        .into_iter()
                        .map(|v| InlineConflictVariant {
                            device_index: v.device_index,
                            device_label: v.device_label,
                            lines: v.lines,
                            default_selected: v.default_selected,
                        })
                        .collect(),
                },
            })
            .collect(),
    };
    rust_view.assemble(&selections)
}

/// Strategy selected by the user to resolve a merge conflict.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum FfiConflictResolution {
    KeepLocal,
    KeepRemote,
    KeepBoth,
    Merged {
        title: Option<String>,
        content: String,
    },
}

impl From<FfiConflictResolution> for ConflictResolution {
    fn from(r: FfiConflictResolution) -> Self {
        match r {
            FfiConflictResolution::KeepLocal => Self::KeepLocal,
            FfiConflictResolution::KeepRemote => Self::KeepRemote,
            FfiConflictResolution::KeepBoth => Self::KeepBoth,
            FfiConflictResolution::Merged { title, content } => Self::Merged { title, content },
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiTrashItem {
    pub key: String,
    pub title: String,
    pub private: bool,
    pub deleted_ms: i64,
}

/// Subset of persisted `AppSettings` exposed to Android.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSettings {
    pub preview_on_open: bool,
    pub trash_days: u32,
    pub attachment_cleanup_days: u32,
    pub remote_addresses: std::collections::HashMap<String, String>,
    pub dark_mode: bool,
    pub auto_lock_minutes: u32,
    pub auto_sync_wifi: bool,
    pub device_name: String,
    pub vault_path: String,
}

/// Real-time reactive engine events pulled by Kotlin via `next_event()`.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum FfiEngineEvent {
    NoteCreated { id: String },
    NoteUpdated { id: String },
    NoteDeleted { id: String },
    ExternalChangeReloaded { id: String },
    VaultUnlocked,
    VaultLocked,
    ConflictDetected { conflict: FfiConflictRecord },
    ConflictResolved { conflict_note_id: String },
    SyncStatusChanged { status: FfiSyncState },
    PeerUpdated { peer: FfiPeerInfo },
    IndexRebuilt { count: u32 },
}

fn convert_engine_event(ev: EngineEvent) -> Option<FfiEngineEvent> {
    match ev {
        EngineEvent::NoteCreated { id } => Some(FfiEngineEvent::NoteCreated { id: id.to_string() }),
        EngineEvent::NoteUpdated { id } => Some(FfiEngineEvent::NoteUpdated { id: id.to_string() }),
        EngineEvent::NoteDeleted { id } => Some(FfiEngineEvent::NoteDeleted { id: id.to_string() }),
        EngineEvent::ExternalChangeReloaded { id } => {
            Some(FfiEngineEvent::ExternalChangeReloaded { id: id.to_string() })
        }
        EngineEvent::VaultUnlocked => Some(FfiEngineEvent::VaultUnlocked),
        EngineEvent::VaultLocked => Some(FfiEngineEvent::VaultLocked),
        EngineEvent::ConflictDetected { conflict } => Some(FfiEngineEvent::ConflictDetected {
            conflict: conflict.into(),
        }),
        EngineEvent::ConflictResolved { conflict_note_id } => {
            Some(FfiEngineEvent::ConflictResolved {
                conflict_note_id: conflict_note_id.to_string(),
            })
        }
        EngineEvent::SyncStatusChanged { status } => Some(FfiEngineEvent::SyncStatusChanged {
            status: status.into(),
        }),
        EngineEvent::PeerUpdated { peer } => {
            Some(FfiEngineEvent::PeerUpdated { peer: peer.into() })
        }
        EngineEvent::IndexRebuilt { count } => Some(FfiEngineEvent::IndexRebuilt {
            count: u32::try_from(count).unwrap_or(u32::MAX),
        }),
        EngineEvent::McpAuditRecorded => None,
    }
}

/// Opens a mobile `AeroNoteBridge` rooted at `vault_dir` on the shared `UniFFI` Tokio runtime.
#[allow(clippy::unused_async)]
#[uniffi::export(async_runtime = "tokio")]
pub async fn open_bridge(vault_dir: String) -> Result<Arc<AeroNoteBridge>, FfiError> {
    let options = EngineOptions {
        vault_path: PathBuf::from(vault_dir),
        device_kind: DeviceKind::Mobile,
        enable_watcher: true,
        enable_auto_lock: true,
        ..EngineOptions::new(PathBuf::new())
    };
    let engine = AeroNoteEngine::open_with_options(&options)?;
    let rx = engine.subscribe();
    Ok(Arc::new(AeroNoteBridge {
        engine,
        events_rx: AsyncMutex::new(rx),
        sync_running: AtomicBool::new(false),
    }))
}

/// Thread-safe `UniFFI` facade over `AeroNoteEngine` owned by the Android Application singleton.
#[derive(uniffi::Object)]
pub struct AeroNoteBridge {
    engine: AeroNoteEngine,
    events_rx: AsyncMutex<broadcast::Receiver<EngineEvent>>,
    sync_running: AtomicBool,
}

impl std::fmt::Debug for AeroNoteBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AeroNoteBridge")
            .field("vault_path", &self.engine.vault_path())
            .field("sync_running", &self.sync_running.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl AeroNoteBridge {
    /// Suspends until the next `EngineEvent` arrives, or returns `None` on shutdown.
    pub async fn next_event(&self) -> Option<FfiEngineEvent> {
        let mut rx = self.events_rx.lock().await;
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if let Some(ffi_ev) = convert_engine_event(ev) {
                        return Some(ffi_ev);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    return Some(FfiEngineEvent::IndexRebuilt { count: 0 });
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }

    /// Gracefully shuts down LAN sync, filesystem watcher, and Private Vault watchdog.
    pub async fn shutdown(&self) {
        self.engine.stop_lan_sync().await;
        self.sync_running.store(false, Ordering::SeqCst);
        self.engine.shutdown();
    }

    // -------------------------------------------------------------------------
    // Notes CRUD, Search & Checklists
    // -------------------------------------------------------------------------

    /// Lists notes matching `filter` (supporting FTS5 search, tag filter, Active/Done, and scope).
    pub fn list_notes(&self, filter: FfiNoteFilter) -> Result<Vec<FfiNoteSummary>, FfiError> {
        let domain_filter = NoteFilter {
            scope: filter.scope.into(),
            done: filter.done,
            tag: filter.tag.filter(|t| !t.trim().is_empty()),
            sort: if filter.done == Some(true) {
                NoteSort::UpdatedDesc
            } else {
                NoteSort::PinnedThenUpdatedDesc
            },
            ..NoteFilter::default()
        };
        let query = filter.query.unwrap_or_default();
        let trimmed = query.trim();
        let summaries = if trimmed.is_empty() {
            self.engine.list_notes(&domain_filter)?
        } else {
            self.engine
                .search_notes(trimmed, &domain_filter)?
                .into_iter()
                .map(|hit| hit.note)
                .collect()
        };
        Ok(summaries.into_iter().map(FfiNoteSummary::from).collect())
    }

    /// Loads a full note by UUID string.
    pub fn get_note(&self, id: String) -> Result<FfiNote, FfiError> {
        let note_id = parse_note_id(&id)?;
        let note = self.engine.get_note(note_id)?;
        let mut ffi: FfiNote = note.into();
        ffi.has_conflict = self.engine.has_conflicts(note_id)?;
        Ok(ffi)
    }

    /// Reads the raw serialized Markdown (with YAML frontmatter) for clipboard copy or share sheet.
    pub fn read_raw_markdown(&self, id: String) -> Result<String, FfiError> {
        let note_id = parse_note_id(&id)?;
        Ok(self.engine.read_raw_markdown(note_id, true)?)
    }

    /// Creates a new public `.md` or Private Vault `.md.enc` note.
    pub fn create_note(
        &self,
        title: String,
        body: String,
        tags: Vec<String>,
        private: bool,
    ) -> Result<FfiNote, FfiError> {
        let note = self.engine.create_note(CreateNoteRequest {
            title,
            content: body,
            tags,
            pinned: false,
            done: false,
            private,
        })?;
        Ok(note.into())
    }

    /// Creates a live UI draft note using an `untitled*.md` placeholder filename until title commit.
    pub fn create_draft_note(
        &self,
        title: String,
        body: String,
        tags: Vec<String>,
        private: bool,
    ) -> Result<FfiNote, FfiError> {
        let note = self.engine.create_draft_note(CreateNoteRequest {
            title,
            content: body,
            tags,
            pinned: false,
            done: false,
            private,
        })?;
        Ok(note.into())
    }

    /// Saves edits to a note's title and/or Markdown body atomically.
    pub fn update_note(
        &self,
        id: String,
        title: Option<String>,
        body: Option<String>,
    ) -> Result<FfiNote, FfiError> {
        let note_id = parse_note_id(&id)?;
        let note = self.engine.update_note(UpdateNoteRequest {
            id: note_id,
            title,
            content: body,
            tags: None,
            expected_updated_at: None,
        })?;
        Ok(note.into())
    }

    /// Syncs a public note's filename and archive folder with its current title and archive state.
    pub fn rename_if_untitled(&self, id: String) -> Result<Option<FfiNote>, FfiError> {
        let note_id = parse_note_id(&id)?;
        Ok(self
            .engine
            .sync_public_filename(note_id)?
            .map(FfiNote::from))
    }

    /// Imports an image attachment (public `attachments/<hash>.<ext>` or encrypted
    /// `private/attachments/<uuid>.enc`) and returns its vault-relative Markdown link target.
    pub fn import_attachment_bytes(
        &self,
        bytes: Vec<u8>,
        private: bool,
    ) -> Result<String, FfiError> {
        Ok(self.engine.import_attachment_bytes(&bytes, private)?)
    }

    /// Reads (and decrypts in memory when private) a vault-local image attachment.
    pub fn read_attachment_bytes(&self, rel_path: String) -> Result<FfiAttachment, FfiError> {
        let data = self.engine.read_attachment(&rel_path)?;
        Ok(FfiAttachment {
            rel_path: data.rel_path,
            extension: data.extension,
            mime_type: data.mime_type,
            bytes: data.bytes,
        })
    }

    /// Toggles the `index`-th Markdown checklist item (`- [ ]` ↔ `- [x]`).
    pub fn toggle_checklist_item(&self, id: String, index: u32) -> Result<FfiNote, FfiError> {
        let note_id = parse_note_id(&id)?;
        let note = self.engine.patch_note(
            note_id,
            NotePatch::ToggleChecklistItem {
                index: index as usize,
            },
        )?;
        Ok(note.into())
    }

    /// Toggles pin status on a note.
    pub fn toggle_pin(&self, id: String) -> Result<FfiNote, FfiError> {
        let note_id = parse_note_id(&id)?;
        Ok(self.engine.toggle_pin(note_id)?.into())
    }

    /// Sets explicit pin status on a note (used by bulk actions).
    pub fn set_pin(&self, id: String, pinned: bool) -> Result<FfiNote, FfiError> {
        let note_id = parse_note_id(&id)?;
        let current = self.engine.get_note(note_id)?;
        if current.frontmatter.pinned == pinned {
            return Ok(current.into());
        }
        Ok(self.engine.toggle_pin(note_id)?.into())
    }

    /// Applies an archive, unarchive, trash, or empty-archive action and returns an undo handle.
    pub fn apply_note_action(
        &self,
        ids: Vec<String>,
        action: FfiNoteAction,
        private: bool,
    ) -> Result<FfiActionResult, FfiError> {
        use aeronote_app::NoteAction;
        let ids = ids
            .iter()
            .map(|id| parse_note_id(id))
            .collect::<Result<Vec<_>, _>>()?;
        let action = match action {
            FfiNoteAction::Archive => NoteAction::Archive,
            FfiNoteAction::Unarchive => NoteAction::Unarchive,
            FfiNoteAction::Trash => NoteAction::Trash,
            FfiNoteAction::EmptyArchive => NoteAction::EmptyArchive,
        };
        let result = self.engine.apply_note_action(&ids, action, private);
        Ok(FfiActionResult {
            count: result.count() as u64,
            skipped: result.skipped as u64,
            undo: Arc::new(FfiUndo(result)),
        })
    }

    /// Reverts a previous `apply_note_action` call and returns how many notes were restored.
    pub fn undo_note_action(&self, undo: Arc<FfiUndo>) -> u64 {
        self.engine.undo_note_action(&undo.0) as u64
    }

    /// Toggles done/archive status on a note.
    pub fn toggle_done(&self, id: String) -> Result<FfiNote, FfiError> {
        let note_id = parse_note_id(&id)?;
        Ok(self.engine.toggle_done(note_id)?.into())
    }

    /// Sets explicit done/archive status on a note (used by bulk actions).
    pub fn set_done(&self, id: String, done: bool) -> Result<FfiNote, FfiError> {
        let note_id = parse_note_id(&id)?;
        let current = self.engine.get_note(note_id)?;
        if current.frontmatter.done == done {
            return Ok(current.into());
        }
        Ok(self.engine.toggle_done(note_id)?.into())
    }

    /// Adds a normalized tag to a note.
    pub fn add_tag(&self, id: String, tag: String) -> Result<FfiNote, FfiError> {
        let note_id = parse_note_id(&id)?;
        let note = self
            .engine
            .set_tags(note_id, TagOperation::Add { tags: vec![tag] })?;
        Ok(note.into())
    }

    /// Removes a tag from a note.
    pub fn remove_tag(&self, id: String, tag: String) -> Result<FfiNote, FfiError> {
        let note_id = parse_note_id(&id)?;
        let note = self
            .engine
            .set_tags(note_id, TagOperation::Remove { tags: vec![tag] })?;
        Ok(note.into())
    }

    /// Soft-deletes a note to `.aeronote/trash/` and records a sync tombstone.
    pub fn delete_note(&self, id: String) -> Result<(), FfiError> {
        let note_id = parse_note_id(&id)?;
        self.engine.delete_note(note_id)?;
        Ok(())
    }

    /// Lists all tags with note counts for public or private scope.
    pub fn list_tags(&self, scope: FfiNoteScope) -> Result<Vec<FfiTagCount>, FfiError> {
        let tags = self.engine.list_tags(scope.into())?;
        Ok(tags
            .into_iter()
            .map(|(tag, count)| FfiTagCount {
                tag,
                count: u32::try_from(count).unwrap_or(u32::MAX),
            })
            .collect())
    }

    /// Rebuilds the disposable SQLite FTS5 index from on-disk Markdown files.
    pub fn rebuild_index(&self) -> Result<u32, FfiError> {
        let count = self.engine.rebuild_index()?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    // -------------------------------------------------------------------------
    // Private Vault (Argon2id + XChaCha20-Poly1305 + Biometric DEK Hook)
    // -------------------------------------------------------------------------

    /// Returns current Private Vault initialization, lock state, and countdown timer.
    pub fn vault_status(&self) -> Result<FfiVaultStatus, FfiError> {
        let initialized = self.engine.is_vault_initialized()?;
        let unlocked = self.engine.is_vault_unlocked();
        let remaining_secs = self.engine.auto_lock_remaining_secs()?;
        let settings = self.engine.settings()?;
        Ok(FfiVaultStatus {
            initialized,
            unlocked,
            remaining_secs,
            auto_lock_minutes: settings.auto_lock_minutes,
        })
    }

    /// Initializes the Private Vault with a 4-digit PIN (runs Argon2id off the UI thread).
    pub async fn setup_vault(&self, mut pin: String) -> Result<(), FfiError> {
        let engine = self.engine.clone();
        let res = tokio::task::spawn_blocking(move || {
            let r = engine.setup_vault(pin.trim());
            pin.zeroize();
            r
        })
        .await
        .map_err(|e| FfiError::Internal {
            reason: format!("vault setup task failed: {e}"),
        })?;
        res.map_err(FfiError::from)
    }

    /// Unlocks the Private Vault with the user's PIN (runs Argon2id off the UI thread).
    pub async fn unlock_vault(&self, mut pin: String) -> Result<u32, FfiError> {
        let engine = self.engine.clone();
        let res = tokio::task::spawn_blocking(move || {
            let r = engine.unlock_vault(pin.trim());
            pin.zeroize();
            r
        })
        .await
        .map_err(|e| FfiError::Internal {
            reason: format!("vault unlock task failed: {e}"),
        })?;
        let count = res?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// Exports the 32-byte DEK while unlocked so Android Keystore AES-GCM can wrap it
    /// behind hardware `BiometricPrompt` authentication.
    pub fn export_unlocked_dek_bytes(&self) -> Result<Vec<u8>, FfiError> {
        let dek = self.engine.clone_unlocked_dek()?;
        Ok(dek.as_bytes().to_vec())
    }

    /// Unlocks the Private Vault immediately using a 32-byte DEK unwrapped by Android Keystore.
    pub fn unlock_vault_with_dek_bytes(&self, mut dek_bytes: Vec<u8>) -> Result<u32, FfiError> {
        if dek_bytes.len() != 32 {
            dek_bytes.zeroize();
            return Err(FfiError::InvalidInput {
                reason: "DEK must be exactly 32 bytes".to_owned(),
            });
        }
        let mut raw = [0u8; 32];
        raw.copy_from_slice(&dek_bytes);
        dek_bytes.zeroize();
        let dek = VaultDek::from_raw_bytes(raw);
        raw.zeroize();
        let count = self.engine.unlock_vault_with_dek(dek)?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// Immediately locks the Private Vault and zeroizes the in-memory DEK.
    pub fn lock_vault(&self) -> bool {
        self.engine.lock_vault()
    }

    /// Verifies `pin` against `private/vault.key` off the UI thread without changing lock state.
    pub async fn verify_vault_pin(&self, mut pin: String) -> Result<bool, FfiError> {
        let engine = self.engine.clone();
        let res = tokio::task::spawn_blocking(move || {
            let r = engine.verify_vault_pin(pin.trim());
            pin.zeroize();
            r
        })
        .await
        .map_err(|e| FfiError::Internal {
            reason: format!("PIN verification task failed: {e}"),
        })?;
        res.map_err(FfiError::from)
    }

    /// Rotates the Private Vault PIN without re-encrypting `.md.enc` files (off UI thread).
    pub async fn change_vault_pin(
        &self,
        mut old_pin: String,
        mut new_pin: String,
    ) -> Result<(), FfiError> {
        let trimmed_new = new_pin.trim();
        if trimmed_new.len() != 4 || !trimmed_new.chars().all(|c| c.is_ascii_digit()) {
            old_pin.zeroize();
            new_pin.zeroize();
            return Err(FfiError::InvalidInput {
                reason: "New PIN must be exactly 4 digits".to_owned(),
            });
        }
        let engine = self.engine.clone();
        let res = tokio::task::spawn_blocking(move || {
            let r = engine.change_vault_pin(old_pin.trim(), new_pin.trim());
            old_pin.zeroize();
            new_pin.zeroize();
            r
        })
        .await
        .map_err(|e| FfiError::Internal {
            reason: format!("PIN rotation task failed: {e}"),
        })?;
        res.map_err(FfiError::from)
    }

    /// Refreshes the Private Vault inactivity timer on user interaction.
    pub fn touch_vault_activity(&self) {
        self.engine.touch_vault_activity();
    }

    // -------------------------------------------------------------------------
    // Pure-LAN Wi-Fi Sync & Pairing (`iroh` + mDNS + QR / SPAKE2 6-digit PIN)
    // -------------------------------------------------------------------------

    /// Returns this Android device's persistent Ed25519 identity and display name.
    pub fn local_device_info(&self) -> Result<FfiLocalDevice, FfiError> {
        let ident = self.engine.device_identity()?;
        let peer_id = self.engine.lan_peer_id();
        Ok(FfiLocalDevice {
            short_peer_id: peer_id.short_fingerprint(),
            peer_id: peer_id.as_str().to_owned(),
            device_name: ident.device_name,
            device_kind: ident.device_kind.into(),
            local_ip: self.engine.lan_local_ip(),
        })
    }

    /// Starts the strict LAN-only `iroh` QUIC endpoint and optional mDNS discovery.
    pub async fn start_lan_sync(&self, enable_mdns: bool) -> Result<String, FfiError> {
        let peer_id = self.engine.start_lan_sync(enable_mdns).await?;
        self.sync_running.store(true, Ordering::SeqCst);
        Ok(peer_id.as_str().to_owned())
    }

    pub async fn start_background_listener(&self) -> Result<(), FfiError> {
        self.engine.start_listener(true, false).await?;
        self.sync_running.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn pause_scheduler(&self) {
        self.engine.stop_auto_sync();
    }

    /// Stops the LAN sync listener and mDNS discovery cleanly.
    pub async fn stop_lan_sync(&self) {
        self.engine.stop_lan_sync().await;
        self.sync_running.store(false, Ordering::SeqCst);
    }

    /// Returns `true` if the LAN sync node is currently active.
    pub fn is_lan_sync_running(&self) -> bool {
        self.sync_running.load(Ordering::SeqCst)
    }

    /// Returns the latest sync state snapshot.
    pub fn sync_state(&self) -> FfiSyncState {
        self.engine.sync_state().into()
    }

    /// Lists all paired and mDNS-discovered nearby peers.
    pub fn list_peers(&self) -> Result<Vec<FfiPeerInfo>, FfiError> {
        Ok(self
            .engine
            .all_lan_peers()?
            .into_iter()
            .map(FfiPeerInfo::from)
            .collect())
    }

    /// Starts a 60-second QR pairing session (auto-starting LAN sync if needed).
    pub async fn start_qr_pairing(&self) -> Result<FfiQrPairing, FfiError> {
        if !self.is_lan_sync_running() {
            self.start_lan_sync(true).await?;
        }
        let session = self.engine.start_qr_pairing()?;
        Ok(FfiQrPairing {
            uri: session.uri.clone(),
            matrix_size: u32::try_from(session.qr.width).unwrap_or(0),
            modules: session.qr.modules.clone(),
            remaining_secs: session.remaining_secs(),
        })
    }

    /// Starts a 60-second 6-digit SPAKE2 PIN pairing session (auto-starting LAN sync if needed).
    pub async fn start_pin_pairing(&self) -> Result<FfiPinPairing, FfiError> {
        if !self.is_lan_sync_running() {
            self.start_lan_sync(true).await?;
        }
        let session = self.engine.start_pin_pairing()?;
        Ok(FfiPinPairing {
            pin: session.pin.clone(),
            remaining_secs: session.remaining_secs(),
        })
    }

    /// Cancels any active QR/PIN pairing window immediately.
    pub fn cancel_pairing(&self) {
        self.engine.cancel_pairing();
    }

    /// Returns this device's active local LAN socket addresses (`ip:port`) when sync is running.
    pub fn local_direct_addrs(&self) -> Vec<String> {
        self.engine
            .lan_direct_addrs()
            .into_iter()
            .map(|a| a.to_string())
            .collect()
    }

    /// Pairs with a LAN peer using a scanned or pasted `aeronote://pair?v=1&...` URI.
    ///
    /// Pass an empty `direct_addrs` list to resolve the peer over LAN mDNS automatically.
    pub async fn pair_with_qr(
        &self,
        uri: String,
        direct_addrs: Vec<String>,
    ) -> Result<FfiPeerInfo, FfiError> {
        if !self.is_lan_sync_running() {
            self.start_lan_sync(true).await?;
        }
        let addrs = parse_optional_addrs(&direct_addrs)?;
        let peer = self.engine.pair_with_qr(uri.trim(), addrs).await?;
        Ok(peer.into())
    }

    /// Pairs with a LAN peer using its `EndpointId` and 6-digit SPAKE2 PIN.
    ///
    /// Pass an empty `direct_addrs` list to resolve the peer over LAN mDNS automatically.
    pub async fn pair_with_pin(
        &self,
        peer_id: String,
        pin: String,
        direct_addrs: Vec<String>,
    ) -> Result<FfiPeerInfo, FfiError> {
        if !self.is_lan_sync_running() {
            self.start_lan_sync(true).await?;
        }
        let id = PeerId::new(peer_id.trim().to_owned())?;
        let addrs = parse_optional_addrs(&direct_addrs)?;
        let peer = self.engine.pair_with_pin(&id, &pin, addrs).await?;
        Ok(peer.into())
    }

    /// Syncs delta notes (including encrypted Private Vault `.md.enc` files) with a paired peer.
    ///
    /// Pass an empty `direct_addrs` list to resolve the peer over LAN mDNS automatically.
    pub async fn sync_with_peer(
        &self,
        peer_id: String,
        direct_addrs: Vec<String>,
    ) -> Result<FfiSyncReport, FfiError> {
        if !self.is_lan_sync_running() {
            self.start_lan_sync(true).await?;
        }
        let id = PeerId::new(peer_id.trim().to_owned())?;
        let addrs = parse_optional_addrs(&direct_addrs)?;
        let report = self.engine.sync_with_peer(&id, addrs).await?;
        Ok(report.into())
    }

    /// Runs a sync pass against every currently paired LAN peer.
    pub async fn sync_all_paired_peers(&self) -> Result<Vec<FfiSyncReport>, FfiError> {
        if !self.is_lan_sync_running() {
            self.start_lan_sync(true).await?;
        }
        let peers = self.engine.paired_peers()?;
        let mut reports = Vec::with_capacity(peers.len());
        let mut last_err = None;
        for peer in peers {
            match self.engine.sync_with_peer(&peer.id, None).await {
                Ok(report) => reports.push(report.into()),
                Err(err) => {
                    tracing::debug!("peer {} unreachable during sync-all: {err}", peer.name);
                    last_err = Some(err);
                }
            }
        }
        if reports.is_empty()
            && let Some(err) = last_err
        {
            return Err(err.into());
        }
        Ok(reports)
    }

    /// Background-worker sync pass: uses a longer direct-IP wake timeout and treats
    /// offline/unreachable peers as a normal non-error outcome so `WorkManager` never
    /// enters battery-draining retry storms while the desktop is off.
    pub async fn sync_all_paired_peers_background(&self) -> Result<Vec<FfiSyncReport>, FfiError> {
        if !self.is_lan_sync_running() {
            self.start_background_listener().await?;
        }
        let peers = self.engine.paired_peers()?;
        let mut reports = Vec::with_capacity(peers.len());
        let mut hard_err = None;
        for peer in peers {
            match self
                .engine
                .sync_with_peer_with_probe_timeout(
                    &peer.id,
                    None,
                    std::time::Duration::from_millis(3_500),
                )
                .await
            {
                Ok(report) => reports.push(report.into()),
                Err(DomainError::PeerUnreachable(msg)) => {
                    tracing::debug!("background sync peer {} unreachable: {msg}", peer.name);
                }
                Err(err) => {
                    tracing::debug!("background sync peer {} error: {err}", peer.name);
                    hard_err = Some(err);
                }
            }
        }
        if reports.is_empty()
            && let Some(err) = hard_err
        {
            return Err(err.into());
        }
        Ok(reports)
    }

    /// Revokes trust for a paired peer so future sync requests from it are rejected.
    pub fn unpair_peer(&self, peer_id: String) -> Result<bool, FfiError> {
        let id = PeerId::new(peer_id.trim().to_owned())?;
        Ok(self.engine.remove_paired_peer(&id)?)
    }

    /// Lists unresolved sync conflict copies.
    pub fn list_conflicts(&self) -> Result<Vec<FfiConflictRecord>, FfiError> {
        Ok(self
            .engine
            .list_conflicts()?
            .into_iter()
            .map(FfiConflictRecord::from)
            .collect())
    }

    /// Computes a diff-only comparison and non-duplicating merge draft for a conflict copy.
    pub fn diff_conflict(&self, conflict_note_id: String) -> Result<FfiConflictDiff, FfiError> {
        let id = parse_note_id(&conflict_note_id)?;
        let diff = self.engine.diff_conflict(id)?;
        let local_name = self
            .engine
            .device_identity()
            .map_or_else(|_| String::new(), |d| d.device_name);
        let peer_name = self
            .engine
            .list_conflicts()?
            .into_iter()
            .find(|c| c.conflict_note_id == id)
            .and_then(|c| c.peer_name);
        let other_label = aeronote_sync::conflict_other_label(peer_name.as_deref(), &local_name);
        Ok(FfiConflictDiff::from_diff(diff, other_label))
    }

    /// Builds an N-way inline conflict view for `note_id` across all of its unresolved conflict copies.
    pub fn inline_conflict_view(&self, note_id: String) -> Result<FfiInlineConflictView, FfiError> {
        let id = parse_note_id(&note_id)?;
        Ok(self.engine.inline_conflict_view(id)?.into())
    }

    /// Saves the assembled merged body onto `note_id`, unions tags, and deletes all conflict copies.
    pub fn resolve_note_conflicts(
        &self,
        note_id: String,
        revision: String,
        content: String,
    ) -> Result<FfiNote, FfiError> {
        let id = parse_note_id(&note_id)?;
        Ok(self
            .engine
            .resolve_note_conflicts(id, &revision, content)?
            .into())
    }

    /// Resolves a sync conflict copy cleanly (`KeepLocal`, `KeepRemote`, `KeepBoth`, `Merged`).
    pub fn resolve_conflict(
        &self,
        conflict_note_id: String,
        resolution: FfiConflictResolution,
    ) -> Result<(), FfiError> {
        let id = parse_note_id(&conflict_note_id)?;
        self.engine.resolve_conflict(id, resolution.into())?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Settings
    // -------------------------------------------------------------------------

    pub fn set_preview_on_open(&self, value: bool) -> Result<FfiSettings, FfiError> {
        self.engine.update_settings(|s| s.preview_on_open = value)?;
        self.get_settings()
    }
    pub fn set_trash_days(&self, value: u32) -> Result<FfiSettings, FfiError> {
        self.engine.update_settings(|s| s.trash_days = value)?;
        self.engine.clean_trash()?;
        self.get_settings()
    }
    pub fn set_attachment_cleanup_days(&self, value: u32) -> Result<FfiSettings, FfiError> {
        self.engine
            .update_settings(|s| s.attachment_cleanup_days = value)?;
        let _ = self.engine.clean_attachments()?;
        self.get_settings()
    }
    pub fn set_remote_address(&self, id: String, address: String) -> Result<FfiSettings, FfiError> {
        self.engine
            .set_remote_address(&PeerId::new(id)?, &address)?;
        self.get_settings()
    }
    pub fn list_trash(&self) -> Result<Vec<FfiTrashItem>, FfiError> {
        Ok(self
            .engine
            .list_trash()?
            .into_iter()
            .map(|t| FfiTrashItem {
                key: t.key,
                title: t.title,
                private: t.private,
                deleted_ms: t.deleted_at.timestamp_millis(),
            })
            .collect())
    }
    pub fn restore_trash(&self, key: String) -> Result<(), FfiError> {
        self.engine.restore_trash(&key)?;
        Ok(())
    }
    pub fn purge_trash(&self, key: String) -> Result<(), FfiError> {
        self.engine.purge_trash(&key)?;
        Ok(())
    }

    /// Returns the persisted settings snapshot.
    pub fn get_settings(&self) -> Result<FfiSettings, FfiError> {
        let settings = self.engine.settings()?;
        let ident = self.engine.device_identity()?;
        Ok(to_ffi_settings(
            &settings,
            ident.device_name,
            self.engine.vault_path().display().to_string(),
        ))
    }

    /// Persists dark vs. light mode preference.
    pub fn set_dark_mode(&self, dark: bool) -> Result<FfiSettings, FfiError> {
        let settings = self.engine.update_settings(|s| {
            s.theme_mode = if dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
        })?;
        let ident = self.engine.device_identity()?;
        Ok(to_ffi_settings(
            &settings,
            ident.device_name,
            self.engine.vault_path().display().to_string(),
        ))
    }

    /// Persists Private Vault auto-lock timeout (`1`, `5`, `10`, `15`, or `30` minutes).
    pub fn set_auto_lock_minutes(&self, minutes: u32) -> Result<FfiSettings, FfiError> {
        let clamped = minutes.clamp(1, 120);
        let settings = self.engine.update_settings(|s| {
            s.auto_lock_minutes = clamped;
        })?;
        let ident = self.engine.device_identity()?;
        Ok(to_ffi_settings(
            &settings,
            ident.device_name,
            self.engine.vault_path().display().to_string(),
        ))
    }

    /// Persists auto-sync on Wi-Fi preference.
    pub fn set_auto_sync_wifi(&self, enabled: bool) -> Result<FfiSettings, FfiError> {
        let settings = self.engine.update_settings(|s| {
            s.auto_sync_wifi = enabled;
        })?;
        let ident = self.engine.device_identity()?;
        Ok(to_ffi_settings(
            &settings,
            ident.device_name,
            self.engine.vault_path().display().to_string(),
        ))
    }

    /// Renames this Android device on LAN mDNS & pairing cards.
    pub fn set_device_name(&self, name: String) -> Result<FfiLocalDevice, FfiError> {
        let ident = self.engine.set_device_name(name)?;
        let peer_id = self.engine.lan_peer_id();
        Ok(FfiLocalDevice {
            short_peer_id: peer_id.short_fingerprint(),
            peer_id: peer_id.as_str().to_owned(),
            device_name: ident.device_name,
            device_kind: ident.device_kind.into(),
            local_ip: self.engine.lan_local_ip(),
        })
    }
}

fn parse_optional_addrs(raw: &[String]) -> Result<Option<Vec<SocketAddr>>, FfiError> {
    if raw.is_empty() {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(raw.len());
    for entry in raw {
        let addr = entry
            .trim()
            .parse::<SocketAddr>()
            .map_err(|e| FfiError::InvalidInput {
                reason: format!("invalid socket address '{entry}': {e}"),
            })?;
        out.push(addr);
    }
    Ok(Some(out))
}

fn parse_note_id(raw: &str) -> Result<NoteId, FfiError> {
    raw.trim()
        .parse::<NoteId>()
        .map_err(|e| FfiError::InvalidInput {
            reason: format!("invalid note id: {e}"),
        })
}

fn to_ffi_checklist_item(idx: usize, item: ChecklistItem) -> FfiChecklistItem {
    FfiChecklistItem {
        index: u32::try_from(idx).unwrap_or(u32::MAX),
        checked: item.checked,
        label: item.label,
    }
}

fn to_ffi_settings(settings: &AppSettings, device_name: String, vault_path: String) -> FfiSettings {
    FfiSettings {
        preview_on_open: settings.preview_on_open,
        trash_days: settings.trash_days,
        attachment_cleanup_days: settings.attachment_cleanup_days,
        remote_addresses: settings.remote_addresses.clone().into_iter().collect(),
        dark_mode: settings.theme_mode == ThemeMode::Dark,
        auto_lock_minutes: settings.auto_lock_minutes,
        auto_sync_wifi: settings.auto_sync_wifi,
        device_name,
        vault_path,
    }
}

/// Verified release handle holding the expected APK digest between check and download.
/// Called from Kotlin on `Dispatchers.IO`.
#[derive(Debug, uniffi::Object)]
pub struct AndroidUpdate(aeronote_update::Update);

#[uniffi::export]
pub fn check_android_update(current: String) -> Result<Option<Arc<AndroidUpdate>>, FfiError> {
    aeronote_update::Update::check(aeronote_update::Target::Android, &current)
        .map(|release| release.map(|u| Arc::new(AndroidUpdate(u))))
        .map_err(|error| {
            tracing::warn!("Android update check failed: {error}");
            FfiError::Internal {
                reason: "Could not check for updates".into(),
            }
        })
}

#[uniffi::export]
impl AndroidUpdate {
    #[must_use]
    pub fn tag(&self) -> String {
        self.0.tag().to_owned()
    }

    pub fn download(&self, cache_dir: String) -> Result<String, FfiError> {
        let dir = PathBuf::from(cache_dir).join("updates");
        std::fs::create_dir_all(&dir).map_err(|e| FfiError::StorageFailed {
            reason: e.to_string(),
        })?;
        let path = dir.join("aeronote.apk");
        self.0
            .download(&dir)
            .map_err(|error| {
                tracing::warn!("Android update download failed: {error}");
                FfiError::Internal {
                    reason: "Could not download and verify the update".into(),
                }
            })?
            .persist(&path)
            .map_err(|e| FfiError::StorageFailed {
                reason: e.to_string(),
            })?;
        Ok(path.to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use aeronote_crypto::KdfParams;

    use super::*;

    fn open_test_bridge(dir: &std::path::Path) -> Arc<AeroNoteBridge> {
        let options = EngineOptions {
            vault_path: dir.to_path_buf(),
            device_kind: DeviceKind::Mobile,
            enable_watcher: false,
            enable_auto_lock: false,
            kdf_params: KdfParams {
                argon2_version: 0x13,
                memory_kib: 1_024,
                time_cost: 1,
                parallelism: 1,
            },
        };
        let engine = AeroNoteEngine::open_with_options(&options).expect("open test engine");
        let rx = engine.subscribe();
        Arc::new(AeroNoteBridge {
            engine,
            events_rx: AsyncMutex::new(rx),
            sync_running: AtomicBool::new(false),
        })
    }

    fn create_trip_checklist(bridge: &AeroNoteBridge) -> FfiNote {
        // Public note CRUD + checklist toggle + untitled rename
        let created = bridge
            .create_note(
                String::new(),
                "Trip checklist\n\n- [ ] Passport\n- [ ] Charger\n".to_owned(),
                vec!["travel".to_owned()],
                false,
            )
            .expect("create note");
        assert_eq!(created.filename, "untitled.md");

        let updated = bridge
            .update_note(created.id.clone(), Some("Japan in spring".to_owned()), None)
            .expect("update title");
        assert_eq!(updated.title, "Japan in spring");
        let renamed = bridge
            .rename_if_untitled(created.id.clone())
            .expect("rename")
            .expect("renamed note");
        assert_eq!(renamed.filename, "japan-in-spring.md");

        let toggled = bridge
            .toggle_checklist_item(created.id.clone(), 0)
            .expect("toggle task");
        assert!(toggled.body.contains("- [x] Passport"));
        toggled
    }

    #[tokio::test]
    async fn ffi_bridge_crud_vault_biometric_dek_and_lan_qr_sync() {
        let dir_a = tempfile::tempdir().expect("tempdir a");
        let dir_b = tempfile::tempdir().expect("tempdir b");

        let bridge_a = open_test_bridge(dir_a.path());
        let bridge_b = open_test_bridge(dir_b.path());

        let dev_a = bridge_a.local_device_info().expect("dev a");
        assert_eq!(dev_a.device_kind, FfiDeviceKind::Mobile);

        let created = create_trip_checklist(&bridge_a);

        // Private Vault setup, DEK export for Android Keystore biometric unlock, lock & instant unlock
        bridge_a
            .setup_vault("1234".to_owned())
            .await
            .expect("setup vault");
        let dek_bytes = bridge_a.export_unlocked_dek_bytes().expect("export dek");
        assert_eq!(dek_bytes.len(), 32);

        let secret = bridge_a
            .create_note(
                "Bank recovery".to_owned(),
                "Top secret phrase".to_owned(),
                vec!["vault".to_owned()],
                true,
            )
            .expect("create private");
        assert!(secret.is_private);

        assert!(bridge_a.lock_vault());
        assert!(matches!(
            bridge_a.get_note(secret.id.clone()),
            Err(FfiError::VaultLocked)
        ));

        let decrypted_count = bridge_a
            .unlock_vault_with_dek_bytes(dek_bytes)
            .expect("biometric dek unlock");
        assert_eq!(decrypted_count, 1);
        assert_eq!(
            bridge_a
                .get_note(secret.id.clone())
                .expect("read private")
                .body
                .trim(),
            "Top secret phrase"
        );

        // Verify the mobile bridge receives a locked vault over QUIC and decrypts it on unlock.
        assert!(bridge_a.lock_vault());
        bridge_a.start_lan_sync(false).await.expect("start a");
        bridge_b.start_lan_sync(false).await.expect("start b");
        let addrs_a = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let addrs = bridge_a.local_direct_addrs();
                if !addrs.is_empty() {
                    break addrs;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("bridge endpoint ready");

        let qr = bridge_a.start_qr_pairing().await.expect("start qr");
        assert!(qr.uri.starts_with("aeronote://pair?v=1&"));
        assert!(qr.matrix_size >= 21);

        let paired = bridge_b
            .pair_with_qr(qr.uri, addrs_a.clone())
            .await
            .expect("pair via qr");
        assert_eq!(paired.id, dev_a.peer_id);

        let report = bridge_b
            .sync_with_peer(dev_a.peer_id.clone(), addrs_a)
            .await
            .expect("sync via ffi");
        assert_eq!(report.files_pulled, 3);
        assert!(matches!(
            bridge_b.get_note(secret.id.clone()),
            Err(FfiError::VaultLocked)
        ));
        assert_eq!(
            bridge_b
                .unlock_vault("1234".into())
                .await
                .expect("unlock peer"),
            1
        );
        let received = bridge_b.get_note(secret.id).expect("decrypted peer note");
        assert!(received.is_private);
        assert_eq!(received.body.trim_end(), secret.body);

        let synced_notes = bridge_b
            .list_notes(FfiNoteFilter {
                scope: FfiNoteScope::PublicOnly,
                done: Some(false),
                tag: None,
                query: Some("Passport".to_owned()),
            })
            .expect("search synced");
        assert_eq!(synced_notes.len(), 1);
        assert_eq!(synced_notes[0].title, "Japan in spring");
        assert_eq!(synced_notes[0].id, created.id);
        assert_eq!(synced_notes[0].task_done, 1);

        bridge_a.shutdown().await;
        bridge_b.shutdown().await;
    }
}
