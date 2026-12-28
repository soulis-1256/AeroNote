use std::fmt::Write as _;
use std::time::{Duration, Instant};

use aeronote_domain::{DomainError, DomainResult, PeerId};
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit, Mac};
use qrcode::{Color, QrCode};
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};

type HmacSha256 = Hmac<Sha256>;

/// Pairing session time-to-live (60 seconds).
pub const PAIRING_TTL: Duration = Duration::from_secs(60);
/// Maximum failed 6-digit PIN attempts before invalidating the pairing session.
pub const MAX_PIN_ATTEMPTS: u8 = 3;
/// TLS 1.3 keying material exporter label binding pairing handshakes to the QUIC session.
pub const TLS_EXPORTER_LABEL: &[u8] = b"aeronote-pair-v1";

/// Rendered QR matrix ready for crisp vector/canvas rendering in GPUI and Compose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    /// Width/height in modules (square matrix).
    pub width: usize,
    /// Row-major `width * width` booleans (`true` = dark module).
    pub modules: Vec<bool>,
}

/// Active QR pairing session hosted on the receiving device.
#[derive(Debug, Clone)]
pub struct QrPairingSession {
    /// 128-bit CSPRNG secret.
    pub secret: [u8; 16],
    /// Canonical `aeronote://pair?v=1&id=...&secret=...&name=...` URI.
    pub uri: String,
    /// Rendered QR matrix for display.
    pub qr: QrMatrix,
    /// Expiration instant (60s TTL).
    pub expires_at: Instant,
}

impl QrPairingSession {
    /// Creates a fresh 60s QR pairing session for `endpoint_id` and `device_name`.
    pub fn generate(endpoint_id: &PeerId, device_name: &str) -> DomainResult<Self> {
        let mut secret = [0u8; 16];
        getrandom::fill(&mut secret)
            .map_err(|e| DomainError::CryptoFailure(format!("OS CSPRNG error: {e}")))?;
        let secret_b32 = BASE32_NOPAD.encode(&secret);
        let encoded_name = percent_encode(device_name);
        let uri = format!(
            "aeronote://pair?v=1&id={}&secret={secret_b32}&name={encoded_name}",
            endpoint_id.as_str()
        );
        let qr = encode_qr_matrix(&uri)?;
        Ok(Self {
            secret,
            uri,
            qr,
            expires_at: Instant::now() + PAIRING_TTL,
        })
    }

    /// Returns `true` if this pairing session is still within its 60s TTL.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        Instant::now() < self.expires_at
    }

    /// Remaining seconds before expiration.
    #[must_use]
    pub fn remaining_secs(&self) -> u64 {
        self.expires_at
            .saturating_duration_since(Instant::now())
            .as_secs()
    }
}

/// Parsed fields from a scanned `aeronote://pair?...` QR code URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedQrPairing {
    /// Protocol version (`1`).
    pub version: u8,
    /// Target peer's Ed25519 `EndpointId`.
    pub peer_id: PeerId,
    /// 128-bit shared pairing secret.
    pub secret: [u8; 16],
    /// Advertised device display name.
    pub device_name: String,
}

/// Parses and validates `aeronote://pair?v=1&id=<EndpointId>&secret=<base32>&name=<name>`.
pub fn parse_qr_uri(uri: &str) -> DomainResult<ParsedQrPairing> {
    let trimmed = uri.trim();
    let query = trimmed.strip_prefix("aeronote://pair?").ok_or_else(|| {
        DomainError::InvalidInput("QR URI must start with aeronote://pair?".to_owned())
    })?;

    let mut version: Option<u8> = None;
    let mut id_raw: Option<String> = None;
    let mut secret_raw: Option<String> = None;
    let mut name_raw: Option<String> = None;

    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "v" => version = v.parse::<u8>().ok(),
                "id" => id_raw = Some(percent_decode(v)),
                "secret" => secret_raw = Some(v.to_owned()),
                "name" => name_raw = Some(percent_decode(v)),
                _ => {}
            }
        }
    }

    let version =
        version.ok_or_else(|| DomainError::InvalidInput("missing QR version".to_owned()))?;
    if version != 1 {
        return Err(DomainError::InvalidInput(format!(
            "unsupported QR pairing version: {version}"
        )));
    }

    let peer_id = PeerId::new(
        id_raw.ok_or_else(|| DomainError::InvalidInput("missing QR endpoint id".to_owned()))?,
    )?;
    let secret_str =
        secret_raw.ok_or_else(|| DomainError::InvalidInput("missing QR secret".to_owned()))?;
    let secret_vec = BASE32_NOPAD
        .decode(secret_str.to_ascii_uppercase().as_bytes())
        .map_err(|e| DomainError::InvalidInput(format!("invalid base32 QR secret: {e}")))?;
    if secret_vec.len() != 16 {
        return Err(DomainError::InvalidInput(format!(
            "expected 16-byte QR secret, got {} bytes",
            secret_vec.len()
        )));
    }
    let mut secret = [0u8; 16];
    secret.copy_from_slice(&secret_vec);

    let device_name = name_raw
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "AeroNote Peer".to_owned());

    Ok(ParsedQrPairing {
        version,
        peer_id,
        secret,
        device_name,
    })
}

/// Active 6-digit PIN pairing session (60s TTL, max 3 attempts, SPAKE2 PAKE).
#[derive(Debug, Clone)]
pub struct PinPairingSession {
    /// Fresh CSPRNG 6-digit PIN (`"000000"..="999999"`).
    pub pin: String,
    /// Expiration instant (60s TTL).
    pub expires_at: Instant,
    /// Remaining verification attempts (starts at 3).
    pub remaining_attempts: u8,
}

impl PinPairingSession {
    /// Generates a fresh CSPRNG 6-digit PIN session (60s TTL, max 3 attempts).
    pub fn generate() -> DomainResult<Self> {
        let mut raw = [0u8; 4];
        getrandom::fill(&mut raw)
            .map_err(|e| DomainError::CryptoFailure(format!("OS CSPRNG error: {e}")))?;
        let num = u32::from_be_bytes(raw) % 1_000_000;
        Ok(Self {
            pin: format!("{num:06}"),
            expires_at: Instant::now() + PAIRING_TTL,
            remaining_attempts: MAX_PIN_ATTEMPTS,
        })
    }

    /// Returns `true` if the session has neither expired nor exhausted its 3 attempts.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        Instant::now() < self.expires_at && self.remaining_attempts > 0
    }

    /// Remaining seconds before expiration.
    #[must_use]
    pub fn remaining_secs(&self) -> u64 {
        self.expires_at
            .saturating_duration_since(Instant::now())
            .as_secs()
    }

    /// Consumes one attempt upon a failed verification.
    pub fn record_failed_attempt(&mut self) {
        self.remaining_attempts = self.remaining_attempts.saturating_sub(1);
    }
}

/// Generates a crisp `QrMatrix` from any URI string.
pub fn encode_qr_matrix(data: &str) -> DomainResult<QrMatrix> {
    let code = QrCode::new(data.as_bytes())
        .map_err(|e| DomainError::SyncFailure(format!("QR code generation failed: {e}")))?;
    let width = code.width();
    let modules = code
        .into_colors()
        .into_iter()
        .map(|c| c == Color::Dark)
        .collect();
    Ok(QrMatrix { width, modules })
}

/// Computes an HMAC-SHA256 challenge/response MAC for QR code pairing bound to the
/// TLS 1.3 session exporter and both peers' Ed25519 `EndpointId`s.
pub fn compute_qr_mac(
    secret: &[u8; 16],
    role_tag: &[u8],
    tls_exporter: &[u8; 32],
    client_id: &str,
    server_id: &str,
    client_nonce: &[u8; 16],
) -> DomainResult<[u8; 32]> {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(secret)
        .map_err(|e| DomainError::CryptoFailure(format!("HMAC init failed: {e}")))?;
    mac.update(b"aeronote-qr-v1|");
    mac.update(role_tag);
    mac.update(b"|");
    mac.update(tls_exporter);
    mac.update(client_id.as_bytes());
    mac.update(b"|");
    mac.update(server_id.as_bytes());
    mac.update(b"|");
    mac.update(client_nonce);
    let tag = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&tag);
    Ok(out)
}

/// Starts SPAKE2 initiator (role A) bound to both peers' Ed25519 `EndpointId`s.
#[must_use]
pub fn spake2_start_client(
    pin: &str,
    client_id: &str,
    server_id: &str,
) -> (Spake2<Ed25519Group>, Vec<u8>) {
    Spake2::<Ed25519Group>::start_a(
        &Password::new(pin.as_bytes()),
        &Identity::new(client_id.as_bytes()),
        &Identity::new(server_id.as_bytes()),
    )
}

/// Starts SPAKE2 responder (role B) bound to both peers' Ed25519 `EndpointId`s.
#[must_use]
pub fn spake2_start_server(
    pin: &str,
    client_id: &str,
    server_id: &str,
) -> (Spake2<Ed25519Group>, Vec<u8>) {
    Spake2::<Ed25519Group>::start_b(
        &Password::new(pin.as_bytes()),
        &Identity::new(client_id.as_bytes()),
        &Identity::new(server_id.as_bytes()),
    )
}

/// Computes key-confirmation MAC over the SPAKE2 shared key + TLS 1.3 session exporter
/// + both Ed25519 `EndpointId`s so active MITM on hostile Wi-Fi fails cryptographically.
pub fn compute_spake2_confirm_mac(
    spake_key: &[u8],
    role_tag: &[u8],
    tls_exporter: &[u8; 32],
    client_id: &str,
    server_id: &str,
) -> DomainResult<[u8; 32]> {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(spake_key)
        .map_err(|e| DomainError::CryptoFailure(format!("SPAKE2 confirm HMAC init failed: {e}")))?;
    mac.update(b"aeronote-spake2-v1|");
    mac.update(role_tag);
    mac.update(b"|");
    mac.update(tls_exporter);
    mac.update(client_id.as_bytes());
    mac.update(b"|");
    mac.update(server_id.as_bytes());
    let tag = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&tag);
    Ok(out)
}

/// Constant-time 32-byte MAC comparison.
#[must_use]
pub fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_uri_round_trips_and_generates_matrix() {
        let peer_id = PeerId::new("abc123def456endpoint").expect("peer id");
        let session = QrPairingSession::generate(&peer_id, "Atlas Desktop").expect("gen qr");
        assert!(session.is_valid());
        assert!(session.qr.width >= 21);
        assert_eq!(
            session.qr.modules.len(),
            session.qr.width * session.qr.width
        );

        let parsed = parse_qr_uri(&session.uri).expect("parse qr uri");
        assert_eq!(parsed.version, 1);
        assert_eq!(parsed.peer_id, peer_id);
        assert_eq!(parsed.secret, session.secret);
        assert_eq!(parsed.device_name, "Atlas Desktop");
    }

    #[test]
    fn spake2_pin_handshake_accepts_matching_pin_and_rejects_wrong_pin() {
        let exporter = [0x42u8; 32];
        let (c_state, c_msg) = spake2_start_client("618392", "client-ed25519", "server-ed25519");
        let (s_state, s_msg) = spake2_start_server("618392", "client-ed25519", "server-ed25519");

        let c_key = c_state.finish(&s_msg).expect("client finish");
        let s_key = s_state.finish(&c_msg).expect("server finish");
        assert_eq!(c_key, s_key);

        let c_mac = compute_spake2_confirm_mac(
            &c_key,
            b"client",
            &exporter,
            "client-ed25519",
            "server-ed25519",
        )
        .expect("c mac");
        let s_mac = compute_spake2_confirm_mac(
            &s_key,
            b"client",
            &exporter,
            "client-ed25519",
            "server-ed25519",
        )
        .expect("s mac");
        assert!(ct_eq_32(&c_mac, &s_mac));

        // Wrong PIN produces different shared secret -> MAC mismatch!
        let (c_bad, c_bad_msg) = spake2_start_client("000000", "client-ed25519", "server-ed25519");
        let (s_good, s_good_msg) =
            spake2_start_server("618392", "client-ed25519", "server-ed25519");
        let k1 = c_bad.finish(&s_good_msg).expect("finish bad");
        let k2 = s_good.finish(&c_bad_msg).expect("finish good");
        assert_ne!(k1, k2);
    }
}
