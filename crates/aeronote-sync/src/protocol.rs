use aeronote_domain::{DeviceKind, DomainError, DomainResult, Hlc, NoteId, NoteKind};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// ALPN for authenticated LAN vault synchronization (`docs/SPEC.md`).
pub const SYNC_ALPN: &[u8] = b"aeronote/sync/1";
/// ALPN for QR & 6-digit SPAKE2 PIN device pairing (`docs/SPEC.md`).
pub const PAIR_ALPN: &[u8] = b"aeronote/pair/1";
/// mDNS service label advertised on the local subnet (`_aeronote._udp.local`).
pub const MDNS_SERVICE_NAME: &str = "aeronote";
/// Wire schema version for manifest exchange (v3 adds `archive/` paths and immutable attachments).
pub const SYNC_PROTOCOL_VERSION: u16 = 3;
/// Hard cap on any single binary `postcard` frame (32 MiB) to guard against `DoS`.
pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

/// Single note entry advertised inside a LAN sync manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestItem {
    /// Stable `UUIDv7` identifier.
    pub id: NoteId,
    /// Public `.md` or opaque encrypted `private/*.md.enc`.
    pub kind: NoteKind,
    /// Vault-relative path.
    pub filename: String,
    /// BLAKE3 hash of exact on-disk file bytes (`[0; 32]` when tombstoned).
    pub content_hash: [u8; 32],
    /// Hybrid Logical Clock timestamp of latest edit or deletion.
    pub hlc: Hlc,
    /// Tombstone flag.
    pub is_deleted: bool,
    /// BLAKE3 hash of this peer's `base_snapshot` (last synced ancestor or deleted revision).
    pub base_hash: Option<[u8; 32]>,
}

/// Initial sync manifest sent by the initiator over stream 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestRequest {
    /// Protocol version (`SYNC_PROTOCOL_VERSION`, currently `3`).
    pub protocol_version: u16,
    /// Initiator's friendly device name.
    pub device_name: String,
    /// Initiator's form factor.
    pub device_kind: DeviceKind,
    /// All known local entries (including tombstones).
    pub entries: Vec<ManifestItem>,
}

/// Responder's manifest reply on stream 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestResponse {
    /// Protocol version (`SYNC_PROTOCOL_VERSION`, currently `3`).
    pub protocol_version: u16,
    /// Responder's friendly device name.
    pub device_name: String,
    /// Responder's form factor.
    pub device_kind: DeviceKind,
    /// All known responder entries (including tombstones).
    pub entries: Vec<ManifestItem>,
    /// `true` when responder is already initiating a concurrent sync with this peer
    /// (deterministic tie-break: initiator releases lock and retries after brief backoff).
    pub busy: bool,
}

/// Sub-stream command after manifest exchange on `aeronote/sync/1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncStreamCommand {
    /// Request exact raw file bytes for `id` from the peer.
    FetchFile {
        /// Target note ID.
        id: NoteId,
    },
    /// Push a newly created, fast-forwarded, or converged file (or tombstone) to the peer.
    PushEntry {
        /// Manifest metadata for the pushed entry.
        item: ManifestItem,
        /// Exact raw file bytes (`None` if `item.is_deleted == true`).
        bytes: Option<Vec<u8>>,
        /// Optional new common base snapshot bytes after clean convergence.
        base_snapshot: Option<Vec<u8>>,
    },
    /// Signal completion of sync session cleanly.
    Done,
}

/// Response to `SyncStreamCommand`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncStreamReply {
    /// File bytes in response to `FetchFile`.
    FileData {
        /// Manifest metadata for the file.
        item: ManifestItem,
        /// Exact raw bytes (`None` if missing/deleted).
        bytes: Option<Vec<u8>>,
    },
    /// Acknowledgment for `PushEntry` or `Done`.
    Ack,
    /// Error encountered on peer.
    Error(String),
}

/// First frame sent by the pairing initiator on `aeronote/pair/1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairClientHello {
    /// QR code flow proving possession of 128-bit secret bound to the TLS 1.3 exporter.
    Qr {
        /// Initiator device name.
        device_name: String,
        /// Initiator form factor.
        device_kind: DeviceKind,
        /// Random 128-bit client challenge nonce.
        client_nonce: [u8; 16],
        /// `HMAC-SHA256(secret, "client" || exporter || client_id || server_id || client_nonce)`.
        client_mac: [u8; 32],
    },
    /// 6-digit PIN SPAKE2 PAKE initiation bound to both `EndpointId`s.
    PinStart {
        /// Initiator device name.
        device_name: String,
        /// Initiator form factor.
        device_kind: DeviceKind,
        /// Outbound SPAKE2 message A.
        spake_msg: Vec<u8>,
    },
}

/// Responder's reply to `PairClientHello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairServerReply {
    /// QR flow accepted; server proves possession of the same secret via `server_mac`.
    QrAccepted {
        /// Responder device name.
        device_name: String,
        /// Responder form factor.
        device_kind: DeviceKind,
        /// `HMAC-SHA256(secret, "server" || exporter || client_id || server_id || client_nonce)`.
        server_mac: [u8; 32],
    },
    /// SPAKE2 message B plus key-confirmation MAC bound to TLS exporter & both `EndpointId`s.
    PinStep {
        /// Responder device name.
        device_name: String,
        /// Responder form factor.
        device_kind: DeviceKind,
        /// Outbound SPAKE2 message B.
        spake_msg: Vec<u8>,
        /// Key-confirmation MAC from responder.
        server_confirm_mac: [u8; 32],
    },
    /// Pairing rejected (expired session, rate limit exceeded, wrong PIN/secret, etc.).
    Rejected {
        /// Human-readable rejection reason.
        reason: String,
    },
}

/// Final client confirmation frame in SPAKE2 PIN pairing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairClientConfirm {
    /// Key-confirmation MAC from initiator.
    pub client_confirm_mac: [u8; 32],
}

/// Final server verdict frame in SPAKE2 PIN pairing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairServerFinal {
    /// `true` if both peers have pinned each other's Ed25519 identity.
    pub accepted: bool,
    /// Optional rejection message.
    pub reason: Option<String>,
}

/// Writes a length-prefixed `postcard` binary frame (`u32 BE length` + payload).
pub async fn write_frame<W, T>(writer: &mut W, msg: &T) -> DomainResult<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let payload = postcard::to_allocvec(msg)
        .map_err(|e| DomainError::SyncFailure(format!("postcard encode error: {e}")))?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(DomainError::SyncFailure(format!(
            "frame too large: {} bytes exceeds limit {MAX_FRAME_BYTES}",
            payload.len()
        )));
    }
    let len = u32::try_from(payload.len())
        .map_err(|_| DomainError::SyncFailure("frame length overflow".to_owned()))?;
    writer
        .write_all(&len.to_be_bytes())
        .await
        .map_err(|e| DomainError::SyncFailure(format!("stream write length failed: {e}")))?;
    writer
        .write_all(&payload)
        .await
        .map_err(|e| DomainError::SyncFailure(format!("stream write payload failed: {e}")))?;
    writer
        .flush()
        .await
        .map_err(|e| DomainError::SyncFailure(format!("stream flush failed: {e}")))?;
    Ok(())
}

/// Reads a length-prefixed `postcard` binary frame.
pub async fn read_frame<R, T>(reader: &mut R) -> DomainResult<T>
where
    R: AsyncRead + Unpin,
    T: for<'de> Deserialize<'de>,
{
    let mut len_buf = [0u8; 4];
    reader
        .read_exact(&mut len_buf)
        .await
        .map_err(|e| DomainError::SyncFailure(format!("stream read length failed: {e}")))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(DomainError::SyncFailure(format!(
            "incoming frame length {len} exceeds maximum {MAX_FRAME_BYTES}"
        )));
    }
    let mut buf = vec![0u8; len];
    reader
        .read_exact(&mut buf)
        .await
        .map_err(|e| DomainError::SyncFailure(format!("stream read payload failed: {e}")))?;
    postcard::from_bytes(&buf)
        .map_err(|e| DomainError::SyncFailure(format!("postcard decode error: {e}")))
}
