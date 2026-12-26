use serde::{Deserialize, Serialize};

use crate::id::NoteId;
use crate::note::ConflictRecord;
use crate::sync::{PeerInfo, SyncState};

/// Broadcast events emitted by `AeroNoteEngine` to Desktop GPUI, Android FFI,
/// MCP observers, and LAN sync triggers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "event")]
pub enum EngineEvent {
    /// A new note was created locally.
    NoteCreated {
        /// Created note ID.
        id: NoteId,
    },
    /// An existing note was edited locally or via MCP/sync.
    NoteUpdated {
        /// Updated note ID.
        id: NoteId,
    },
    /// A note was deleted and tombstoned.
    NoteDeleted {
        /// Deleted note ID.
        id: NoteId,
    },
    /// A genuine external disk edit (e.g. Neovim or git) was detected and indexed.
    ExternalChangeReloaded {
        /// Affected note ID.
        id: NoteId,
    },
    /// The Private Vault was unlocked in memory.
    VaultUnlocked,
    /// The Private Vault was locked (manual or auto-lock) and its DEK zeroized.
    VaultLocked,
    /// A LAN merge conflict copy was created and needs user attention.
    ConflictDetected {
        /// Details of the conflict pair.
        conflict: ConflictRecord,
    },
    /// A merge conflict was resolved.
    ConflictResolved {
        /// Resolved conflict note ID.
        conflict_note_id: NoteId,
    },
    /// LAN sync status transitioned.
    SyncStatusChanged {
        /// New sync status.
        status: SyncState,
    },
    /// A peer was discovered, paired, unpaired, or synced.
    PeerUpdated {
        /// Updated peer info.
        peer: PeerInfo,
    },
    /// The disposable SQLite FTS5 index was rebuilt from disk.
    IndexRebuilt {
        /// Number of indexed public notes.
        count: usize,
    },
    /// A new MCP tool or resource audit entry was recorded.
    McpAuditRecorded,
}
