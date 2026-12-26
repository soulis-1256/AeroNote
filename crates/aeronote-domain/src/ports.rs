use crate::error::DomainResult;
use crate::hlc::Hlc;
use crate::id::NoteId;
use crate::note::{Note, NoteFilter, NoteSummary, SearchHit};
use crate::sync::SyncEntry;

/// Outbound port for persistent note storage and search indexing.
pub trait NoteRepository: Send + Sync {
    /// Lists public notes matching `filter`.
    fn list_public(&self, filter: &NoteFilter) -> DomainResult<Vec<NoteSummary>>;

    /// Performs full-text search across indexed public notes.
    fn search_public(&self, query: &str, filter: &NoteFilter) -> DomainResult<Vec<SearchHit>>;

    /// Reads a public note from disk by `NoteId`.
    fn load_public(&self, id: NoteId) -> DomainResult<Note>;

    /// Atomically writes a public note to disk and updates the derived index.
    fn save_public(&self, note: &mut Note, hlc: Hlc) -> DomainResult<()>;

    /// Deletes a public note, moves a backup to trash, and records a tombstone.
    fn delete_public(&self, id: NoteId, hlc: Hlc) -> DomainResult<()>;
}

/// Outbound port for sync metadata persistence (`.aeronote/index.db` `sync_meta`).
pub trait SyncMetadataStore: Send + Sync {
    /// Returns all sync entries (public and private, including tombstones).
    fn list_sync_entries(&self) -> DomainResult<Vec<SyncEntry>>;

    /// Looks up a single sync entry by `NoteId`.
    fn get_sync_entry(&self, id: NoteId) -> DomainResult<Option<SyncEntry>>;

    /// Inserts or updates a sync entry.
    fn upsert_sync_entry(&self, entry: &SyncEntry) -> DomainResult<()>;

    /// Prunes tombstones older than `cutoff_physical_ms`.
    fn prune_tombstones_before(&self, cutoff_physical_ms: u64) -> DomainResult<usize>;
}

/// Outbound port for Private Vault authenticated encryption.
pub trait VaultCipher: Send + Sync {
    /// Encrypts plaintext Markdown bytes bound to `note_id` via AEAD AAD.
    fn encrypt_note(&self, note_id: NoteId, plaintext: &[u8]) -> DomainResult<Vec<u8>>;

    /// Decrypts and authenticates `.md.enc` ciphertext bytes bound to `note_id`.
    fn decrypt_note(&self, note_id: NoteId, ciphertext: &[u8]) -> DomainResult<Vec<u8>>;
}
