use aeronote_domain::{
    ConflictRecord, DeviceKind, DomainResult, Hlc, NoteId, NoteKind, PeerId, SyncEntry,
};
use chrono::{DateTime, Utc};

use crate::merge::PublicDocCodec;

/// Hexagonal port implemented by `AeroNoteEngine` (and in-memory test harnesses)
/// allowing `aeronote-sync` to run pure-LAN synchronization without depending on
/// `rusqlite`, `aeronote-storage`, or UI crates.
pub trait SyncVaultHost: PublicDocCodec + Send + Sync {
    /// Friendly local device name advertised during pairing & sync.
    fn device_name(&self) -> String;

    /// Local device form factor.
    fn device_kind(&self) -> DeviceKind;

    /// Returns `true` ONLY if `peer_id` is pinned in `peers.toml` (Zero-Trust gate).
    fn is_peer_paired(&self, peer_id: &PeerId) -> DomainResult<bool>;

    /// Persists a newly paired peer's pinned Ed25519 identity into `peers.toml`.
    fn record_paired_peer(
        &self,
        peer_id: PeerId,
        device_name: String,
        device_kind: DeviceKind,
    ) -> DomainResult<()>;

    /// Updates `last_synced_at` for a paired peer after a successful sync round.
    fn mark_peer_synced(&self, peer_id: &PeerId, synced_at: DateTime<Utc>) -> DomainResult<()>;

    /// Advances the local monotonic HLC clock.
    fn next_hlc(&self) -> Hlc;

    /// Merges a received remote HLC into the local clock.
    fn receive_hlc(&self, remote: Hlc) -> Hlc;

    /// Returns all tracked sync entries (public `.md`, private `.md.enc`, and tombstones).
    fn list_sync_entries(&self) -> DomainResult<Vec<SyncEntry>>;

    /// Looks up a single tracked sync entry by `NoteId`.
    fn get_sync_entry(&self, id: NoteId) -> DomainResult<Option<SyncEntry>>;

    /// Reads exact on-disk file bytes for a relative vault path (`foo.md` or `private/<uuid>.md.enc`).
    fn read_file_bytes(&self, filename: &str) -> DomainResult<Vec<u8>>;

    /// Atomically writes file bytes, updates the index (for public `.md` only - never decrypts private!),
    /// and updates `sync_meta` including `base_snapshot`.
    ///
    /// `source_peer` identifies the peer that originated the update (so auto-sync does not echo
    /// a redundant sync straight back to it), or `None` when the local node produced a new
    /// merged/conflict revision that must be pushed back.
    #[allow(clippy::too_many_arguments)]
    fn apply_synced_file(
        &self,
        id: NoteId,
        kind: NoteKind,
        filename: &str,
        bytes: &[u8],
        hlc: Hlc,
        base_snapshot: Option<Vec<u8>>,
        source_peer: Option<&PeerId>,
    ) -> DomainResult<()>;

    /// Updates the `base_snapshot` (and optionally HLC) of an existing synced entry without rewriting disk.
    fn update_sync_meta(&self, entry: &SyncEntry) -> DomainResult<()>;

    /// Applies a replicated tombstone deletion (removes live file, backs up to trash, stores tombstone).
    fn apply_synced_delete(
        &self,
        id: NoteId,
        kind: NoteKind,
        filename: &str,
        hlc: Hlc,
        deleted_hash: Option<[u8; 32]>,
        source_peer: Option<&PeerId>,
    ) -> DomainResult<()>;

    /// Emits a conflict notification when an overlapping edit or edit-vs-delete conflict copy is created.
    fn notify_conflict(&self, conflict: ConflictRecord);
}
