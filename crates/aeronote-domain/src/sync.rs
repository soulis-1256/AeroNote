use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::hlc::Hlc;
use crate::id::{NoteId, PeerId};
use crate::note::NoteKind;

/// Per-note sync metadata tracked in `.aeronote/index.db` (`sync_meta` table)
/// and exchanged in LAN manifests (`docs/SPEC.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncEntry {
    /// Stable `UUIDv7` of the note.
    pub id: NoteId,
    /// Public `.md` vs. Private `.md.enc` ciphertext.
    pub kind: NoteKind,
    /// Vault-relative filename (`foo.md` or `private/<uuid>.md.enc`).
    pub filename: String,
    /// BLAKE3 digest of live file bytes. On a relayed tombstone with no local snapshot,
    /// this stores the deleted revision's digest (or all zeros if unknown); over the wire,
    /// tombstone digests are sent in `base_hash` instead.
    pub content_hash: [u8; 32],
    /// Hybrid Logical Clock timestamp of the latest revision or deletion.
    pub hlc: Hlc,
    /// Tombstone marker preventing deleted notes from resurrecting.
    pub is_deleted: bool,
    /// Last mutually synced raw file bytes for deterministic 3-way merging.
    pub base_snapshot: Option<Vec<u8>>,
}

/// Device form factor advertised over mDNS and shown in the LAN Sync UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    /// Desktop GPUI app (Linux / Windows).
    #[default]
    Desktop,
    /// Android Compose app.
    Mobile,
}

/// Discovered or paired LAN peer metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerInfo {
    /// Pinned Ed25519 `EndpointId`.
    pub id: PeerId,
    /// User-configurable friendly device name (e.g. `Amber Otter`, `soulis-cachyos`).
    pub name: String,
    /// Desktop vs. Mobile icon hint.
    pub device_kind: DeviceKind,
    /// Whether this peer's Ed25519 identity is pinned in `peers.toml`.
    pub paired: bool,
    /// Whether this peer was recently discovered via mDNS on the local subnet.
    pub online: bool,
    /// Preferred local LAN IP address (live when online, or last known when paired).
    #[serde(default)]
    pub local_ip: Option<String>,
    /// Timestamp when this peer was paired (for paired devices).
    #[serde(default)]
    pub paired_at: Option<DateTime<Utc>>,
    /// Timestamp of the last completed sync with this peer.
    pub last_synced_at: Option<DateTime<Utc>>,
}

/// Current LAN sync engine status.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum SyncState {
    /// Not actively transferring files.
    #[default]
    Idle,
    /// Actively syncing with a peer (or scanning).
    Syncing {
        /// Optional peer display name.
        peer_name: Option<String>,
    },
    /// Completed a sync cycle cleanly.
    Completed {
        /// UTC timestamp of completion.
        synced_at: DateTime<Utc>,
    },
    /// Encountered a recoverable LAN sync error.
    Error {
        /// Human-readable error message.
        message: String,
    },
}
