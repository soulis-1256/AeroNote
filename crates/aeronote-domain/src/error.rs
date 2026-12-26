use thiserror::Error;

use crate::id::NoteId;

/// Canonical domain & application error taxonomy shared across all crates.
#[derive(Debug, Error)]
pub enum DomainError {
    /// Invalid UUID string for a `NoteId`.
    #[error("invalid note id: {0}")]
    InvalidNoteId(String),

    /// Requested note does not exist (or is inaccessible).
    #[error("note not found: {0}")]
    NoteNotFound(String),

    /// Operation requires the Private Vault to be unlocked.
    #[error("private vault is locked")]
    VaultLocked,

    /// Attempted to initialize a vault that already has a `vault.key`.
    #[error("private vault is already initialized")]
    VaultAlreadyInitialized,

    /// Attempted to unlock a vault before setting up a PIN.
    #[error("private vault is not initialized")]
    VaultNotInitialized,

    /// Supplied PIN failed validation or key unwrapping.
    #[error("invalid private vault PIN")]
    InvalidPin,

    /// Cryptographic operation failed (key derivation, RNG, or AEAD).
    #[error("cryptographic failure: {0}")]
    CryptoFailure(String),

    /// Authenticated encryption tag mismatch, truncated header, or AAD mismatch.
    #[error("corrupt or tampered encrypted payload: {0}")]
    CorruptCiphertext(String),

    /// Filesystem, YAML frontmatter, or SQLite index failure.
    #[error("storage error: {0}")]
    StorageFailure(String),

    /// Optimistic concurrency check (`expected_updated_at`) failed.
    #[error("optimistic concurrency check failed for note {id}")]
    OptimisticLockFailed {
        /// Conflicting note ID.
        id: NoteId,
    },

    /// Security policy denied the action (e.g. MCP read-only or Private Vault safety lock).
    #[error("access denied: {0}")]
    AccessDenied(String),

    /// Invalid user or API input.
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// LAN sync protocol or transport failure.
    #[error("sync error: {0}")]
    SyncFailure(String),

    /// Paired sync peer is offline or currently unreachable (normal for sleeping mobile devices).
    #[error("{0}")]
    PeerUnreachable(String),

    /// Local single-instance IPC failure.
    #[error("IPC error: {0}")]
    IpcFailure(String),
}

/// Convenience result alias used across `AeroNote` crates.
pub type DomainResult<T> = Result<T, DomainError>;
