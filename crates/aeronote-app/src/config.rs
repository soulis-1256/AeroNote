use std::fs;
use std::path::{Path, PathBuf};

use aeronote_domain::{DeviceKind, DomainError, DomainResult, PeerId, PeerInfo};
use aeronote_storage::{atomic_write_bytes, atomic_write_secret_bytes};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Visual appearance mode mapped to `AeroNote` light & dark palettes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    /// Default light theme (`#faf9f6` warm paper surface).
    #[default]
    Light,
    /// Default dark theme (`#141518` charcoal surface).
    Dark,
}

/// Persistent local Ed25519 device identity stored at `<vault>/.aeronote/device.toml`.
///
/// **Invariant:** Never stored in `std::env::temp_dir()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceIdentityConfig {
    /// Hex-encoded 32-byte Ed25519 secret seed (used directly by `iroh::SecretKey`).
    pub secret_seed_hex: String,
    /// Friendly local device name displayed during LAN pairing.
    pub device_name: String,
    /// Device form factor (`desktop` | `mobile`).
    #[serde(default)]
    pub device_kind: DeviceKind,
    /// Deterministic 64-bit node tie-breaker derived from the Ed25519 seed for HLCs.
    pub node_id_prefix: u64,
}

impl DeviceIdentityConfig {
    /// Loads `<vault>/.aeronote/device.toml` or generates and persists a new Ed25519 identity.
    pub fn load_or_create(vault_root: &Path, default_kind: DeviceKind) -> DomainResult<Self> {
        let path = vault_root.join(".aeronote").join("device.toml");
        if path.exists() {
            let raw = fs::read_to_string(&path).map_err(|e| {
                DomainError::StorageFailure(format!("failed to read device.toml: {e}"))
            })?;
            let mut parsed: Self = toml::from_str(&raw).map_err(|e| {
                DomainError::StorageFailure(format!("failed to parse device.toml: {e}"))
            })?;
            // Validate seed decodes to 32 bytes.
            let seed = parsed.secret_seed_bytes()?;
            // Replace blank or generic placeholder names with a friendly generated name.
            if matches!(
                parsed.device_name.trim(),
                "" | "AeroNote Android" | "AeroNote Desktop"
            ) {
                parsed.device_name = generate_playful_device_name(&seed);
                let _ = parsed.save(vault_root);
            }
            return Ok(parsed);
        }

        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed)
            .map_err(|e| DomainError::CryptoFailure(format!("OS CSPRNG error: {e}")))?;
        let digest = blake3::derive_key("aeronote hlc node prefix v1", &seed);
        let node_id_prefix = u64::from_be_bytes([
            digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
        ]);
        let device_name = detect_default_device_name(default_kind, &seed);

        let cfg = Self {
            secret_seed_hex: encode_hex(&seed),
            device_name,
            device_kind: default_kind,
            node_id_prefix,
        };
        cfg.save(vault_root)?;
        Ok(cfg)
    }

    /// Atomically saves `device.toml` into `<vault>/.aeronote/device.toml` with owner-only permissions on Unix.
    pub fn save(&self, vault_root: &Path) -> DomainResult<()> {
        let path = vault_root.join(".aeronote").join("device.toml");
        let serialized = toml::to_string_pretty(self).map_err(|e| {
            DomainError::StorageFailure(format!("failed to serialize device.toml: {e}"))
        })?;
        let _ = atomic_write_secret_bytes(vault_root, &path, serialized.as_bytes(), None)?;
        Ok(())
    }

    /// Decodes the 32-byte secret key seed.
    pub fn secret_seed_bytes(&self) -> DomainResult<[u8; 32]> {
        decode_hex_32(&self.secret_seed_hex)
    }

    /// Computes a stable display fingerprint before `iroh` initializes its public key.
    #[must_use]
    pub fn fallback_peer_id(&self) -> String {
        let hash = blake3::derive_key(
            "aeronote device fallback id",
            self.secret_seed_hex.as_bytes(),
        );
        encode_hex(&hash)
    }
}

/// Single pinned peer entry stored in `<vault>/.aeronote/peers.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedPeerRecord {
    /// Pinned Ed25519 `EndpointId`.
    pub id: PeerId,
    /// Peer's friendly device name.
    pub name: String,
    /// Peer form factor.
    #[serde(default)]
    pub device_kind: DeviceKind,
    /// UTC timestamp when pairing completed.
    pub paired_at: DateTime<Utc>,
    /// UTC timestamp of the most recent successful sync.
    #[serde(default)]
    pub last_synced_at: Option<DateTime<Utc>>,
    /// Most recently observed local LAN IP address of this peer.
    #[serde(default)]
    pub last_ip: Option<String>,
}

impl PairedPeerRecord {
    /// Converts this persisted peer record into a runtime `PeerInfo`.
    #[must_use]
    pub fn to_peer_info(&self, online: bool, live_ip: Option<String>) -> PeerInfo {
        PeerInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            device_kind: self.device_kind,
            paired: true,
            online,
            local_ip: live_ip.or_else(|| self.last_ip.clone()),
            paired_at: Some(self.paired_at),
            last_synced_at: self.last_synced_at,
        }
    }
}

/// Persistent pinned peers registry (`<vault>/.aeronote/peers.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeersConfig {
    /// Pinned paired peers allowed to connect on `aeronote/sync/1`.
    #[serde(default)]
    pub peers: Vec<PairedPeerRecord>,
}

impl PeersConfig {
    /// Loads `<vault>/.aeronote/peers.toml`, or creates an empty registry if missing.
    pub fn load_or_create(vault_root: &Path) -> DomainResult<Self> {
        let path = vault_root.join(".aeronote").join("peers.toml");
        if path.exists() {
            let raw = fs::read_to_string(&path).map_err(|e| {
                DomainError::StorageFailure(format!("failed to read peers.toml: {e}"))
            })?;
            return toml::from_str(&raw).map_err(|e| {
                DomainError::StorageFailure(format!("failed to parse peers.toml: {e}"))
            });
        }
        let cfg = Self::default();
        cfg.save(vault_root)?;
        Ok(cfg)
    }

    /// Atomically persists `peers.toml`.
    pub fn save(&self, vault_root: &Path) -> DomainResult<()> {
        let path = vault_root.join(".aeronote").join("peers.toml");
        let serialized = toml::to_string_pretty(self).map_err(|e| {
            DomainError::StorageFailure(format!("failed to serialize peers.toml: {e}"))
        })?;
        let _ = atomic_write_bytes(vault_root, &path, serialized.as_bytes(), None)?;
        Ok(())
    }

    /// Returns `true` if `peer_id` is pinned in `peers.toml`.
    #[must_use]
    pub fn is_paired(&self, peer_id: &PeerId) -> bool {
        self.peers.iter().any(|p| &p.id == peer_id)
    }

    /// Inserts or updates a paired peer record.
    pub fn upsert(&mut self, record: PairedPeerRecord) {
        if let Some(existing) = self.peers.iter_mut().find(|p| p.id == record.id) {
            *existing = record;
        } else {
            self.peers.push(record);
        }
    }

    /// Removes a peer by `PeerId`, returning `true` if removed.
    pub fn remove(&mut self, peer_id: &PeerId) -> bool {
        let before = self.peers.len();
        self.peers.retain(|p| &p.id != peer_id);
        self.peers.len() != before
    }
}

/// Persistent application settings stored at `<vault>/.aeronote/settings.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub struct AppSettings {
    pub preview_on_open: bool,
    /// Desktop Compact window override for opening notes in preview mode (`None` falls back to `preview_on_open`).
    #[serde(default)]
    pub preview_on_open_compact: Option<bool>,
    /// Desktop Full window override for opening notes in preview mode (`None` falls back to `preview_on_open`).
    #[serde(default)]
    pub preview_on_open_full: Option<bool>,
    /// Smooth Neovide-style typing cursor animation on Desktop.
    #[serde(default = "default_true")]
    pub smooth_typing: bool,
    pub trash_days: u32,
    /// Automatically delete unreferenced attachment files after this many days (`0` = never).
    pub attachment_cleanup_days: u32,
    pub window_mode: WindowPreference,
    pub last_expanded: bool,
    pub matugen: bool,
    pub remote_addresses: std::collections::BTreeMap<String, String>,
    /// Orbit Light vs. Dark mode.
    pub theme_mode: ThemeMode,
    /// Hide compact popover on window blur unless pinned.
    pub hide_on_blur: bool,
    /// Pin the Expanded window across all Hyprland workspaces (Compact is always pinned).
    pub pin_expanded_window: bool,
    /// Launch `AeroNote` automatically in the system tray at login.
    pub start_on_startup: bool,
    /// Private Vault inactivity auto-lock duration in minutes (`1 | 5 | 10 | 15 | 30`).
    pub auto_lock_minutes: u32,
    /// Enable OS biometric unlock (Android `BiometricPrompt`).
    pub biometric_unlock: bool,
    /// Enable automatic LAN Wi-Fi sync with paired peers.
    pub auto_sync_wifi: bool,
    /// Opt in to checking GitHub for new desktop releases.
    pub check_for_updates: bool,
    /// Android 12+ Material You dynamic color toggle.
    pub dynamic_color: bool,
    /// Whether the MCP server integration is enabled.
    pub mcp_enabled: bool,
    /// Whether MCP write tools are allowed (`false` = read-only mode).
    pub mcp_allow_writes: bool,
    /// Whether optional loopback Streamable HTTP MCP transport is enabled.
    pub mcp_http_enabled: bool,
    /// Loopback HTTP port for Streamable HTTP MCP transport (default `3737`).
    pub mcp_http_port: u16,
    /// Auto-generated bearer token required by Streamable HTTP MCP transport.
    pub mcp_http_token: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Light,
            preview_on_open: false,
            preview_on_open_compact: None,
            preview_on_open_full: None,
            smooth_typing: true,
            trash_days: 30,
            attachment_cleanup_days: 30,
            window_mode: WindowPreference::Compact,
            last_expanded: false,
            matugen: false,
            remote_addresses: std::collections::BTreeMap::new(),
            hide_on_blur: false,
            pin_expanded_window: false,
            start_on_startup: false,
            auto_lock_minutes: 5,
            biometric_unlock: true,
            auto_sync_wifi: true,
            check_for_updates: false,
            dynamic_color: false,
            mcp_enabled: true,
            mcp_allow_writes: false,
            mcp_http_enabled: false,
            mcp_http_port: 3737,
            mcp_http_token: generate_random_token(),
        }
    }
}

impl AppSettings {
    /// Effective "open in preview" setting for the Desktop Compact window.
    #[must_use]
    pub const fn preview_on_open_compact(&self) -> bool {
        match self.preview_on_open_compact {
            Some(v) => v,
            None => self.preview_on_open,
        }
    }

    /// Effective "open in preview" setting for the Desktop Full window.
    #[must_use]
    pub const fn preview_on_open_full(&self) -> bool {
        match self.preview_on_open_full {
            Some(v) => v,
            None => self.preview_on_open,
        }
    }

    /// Loads `<vault>/.aeronote/settings.toml` or writes defaults on first run.
    pub fn load_or_create(vault_root: &Path) -> DomainResult<Self> {
        let path = vault_root.join(".aeronote").join("settings.toml");
        if path.exists() {
            let raw = fs::read_to_string(&path).map_err(|e| {
                DomainError::StorageFailure(format!("failed to read settings.toml: {e}"))
            })?;
            let mut settings: Self = toml::from_str(&raw).map_err(|e| {
                DomainError::StorageFailure(format!("failed to parse settings.toml: {e}"))
            })?;
            if settings.mcp_http_token.trim().is_empty() {
                settings.mcp_http_token = generate_random_token();
                settings.save(vault_root)?;
            }
            return Ok(settings);
        }
        let settings = Self::default();
        settings.save(vault_root)?;
        Ok(settings)
    }

    /// Atomically persists `settings.toml` with owner-only permissions on Unix.
    pub fn save(&self, vault_root: &Path) -> DomainResult<()> {
        let path = vault_root.join(".aeronote").join("settings.toml");
        let serialized = toml::to_string_pretty(self).map_err(|e| {
            DomainError::StorageFailure(format!("failed to serialize settings.toml: {e}"))
        })?;
        let _ = atomic_write_secret_bytes(vault_root, &path, serialized.as_bytes(), None)?;
        Ok(())
    }
}

/// Returns the default persistent desktop vault directory (`~/Documents/AeroNote`).
///
/// Never falls back to `std::env::temp_dir()`.
#[must_use]
pub fn default_vault_dir() -> PathBuf {
    if let Some(docs) = dirs::document_dir() {
        return docs.join("AeroNote");
    }
    if let Some(home) = dirs::home_dir() {
        return home.join("Documents").join("AeroNote");
    }
    if let Some(data) = dirs::data_local_dir() {
        return data.join("AeroNote");
    }
    PathBuf::from("AeroNote")
}

/// Generates a 256-bit cryptographically random hex bearer token.
#[must_use]
pub fn generate_random_token() -> String {
    let mut bytes = [0u8; 32];
    if getrandom::fill(&mut bytes).is_err() {
        // Fallback entropy using UUIDv7 if OS RNG somehow failed (should never occur).
        let a = uuid::Uuid::now_v7();
        let b = uuid::Uuid::now_v7();
        bytes[..16].copy_from_slice(a.as_bytes());
        bytes[16..].copy_from_slice(b.as_bytes());
    }
    encode_hex(&bytes)
}

/// Generates a playful LocalSend-style friendly device name (e.g. `Amber Otter`, `Velvet Fox`)
/// deterministically derived from the device's random 32-byte identity seed.
#[must_use]
pub fn generate_playful_device_name(seed: &[u8; 32]) -> String {
    const ADJECTIVES: &[&str] = &[
        "Amber", "Breezy", "Bright", "Calm", "Cedar", "Clever", "Cobalt", "Coral", "Crisp",
        "Dapper", "Dusk", "Ember", "Frosty", "Gentle", "Golden", "Hazel", "Indigo", "Ivory",
        "Jolly", "Lively", "Lunar", "Maple", "Mellow", "Mint", "Misty", "Mossy", "Nimble", "Noble",
        "Ochre", "Opal", "Pebble", "Pine", "Plucky", "Quiet", "Rosy", "Rustic", "Saffron",
        "Silver", "Solar", "Spry", "Starry", "Sunny", "Swift", "Tidal", "Velvet", "Warm", "Wild",
        "Willow",
    ];
    const NOUNS: &[&str] = &[
        "Alpaca", "Badger", "Beaver", "Bobcat", "Canary", "Condor", "Corgi", "Crane", "Dolphin",
        "Dove", "Falcon", "Ferret", "Finch", "Firefly", "Fox", "Gecko", "Gopher", "Heron",
        "Huskie", "Ibex", "Jay", "Kiwi", "Koala", "Lemur", "Loon", "Lynx", "Magpie", "Marmot",
        "Marten", "Newt", "Ocelot", "Orca", "Osprey", "Otter", "Owl", "Panda", "Puffin", "Quail",
        "Rabbit", "Raven", "Robin", "Seal", "Sparrow", "Swallow", "Toucan", "Turtle", "Walrus",
        "Wren",
    ];
    let hash = blake3::derive_key("aeronote playful device name v1", seed);
    let adj_idx = usize::from(u16::from_be_bytes([hash[0], hash[1]])) % ADJECTIVES.len();
    let noun_idx = usize::from(u16::from_be_bytes([hash[2], hash[3]])) % NOUNS.len();
    format!("{} {}", ADJECTIVES[adj_idx], NOUNS[noun_idx])
}

fn detect_default_device_name(kind: DeviceKind, seed: &[u8; 32]) -> String {
    if kind == DeviceKind::Desktop {
        if let Ok(host) = std::env::var("HOSTNAME") {
            let trimmed = host.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("localhost") {
                return trimmed.to_owned();
            }
        }
        #[cfg(unix)]
        if let Ok(raw) = fs::read_to_string("/etc/hostname") {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("localhost") {
                return trimmed.to_owned();
            }
        }
    }
    generate_playful_device_name(seed)
}

/// Lowercase hex encoder (zero external crate overhead).
#[must_use]
pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(HEX[(b >> 4) as usize]));
        out.push(char::from(HEX[(b & 0x0f) as usize]));
    }
    out
}

/// Decodes a 64-char hex string into `[u8; 32]`.
pub fn decode_hex_32(hex: &str) -> DomainResult<[u8; 32]> {
    let s = hex.trim();
    if s.len() != 64 {
        return Err(DomainError::StorageFailure(format!(
            "expected 64 hex chars for 32-byte seed, got {}",
            s.len()
        )));
    }
    let mut out = [0u8; 32];
    let (chunks, _) = s.as_bytes().as_chunks::<2>();
    for (idx, chunk) in chunks.iter().enumerate() {
        let hi = hex_nibble(chunk[0])?;
        let lo = hex_nibble(chunk[1])?;
        out[idx] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> DomainResult<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(DomainError::StorageFailure(
            "invalid hex character in device key".to_owned(),
        )),
    }
}

const fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowPreference {
    #[default]
    Compact,
    Full,
    Last,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_settings_keys_are_ignored_on_load() {
        let raw = r#"
            theme_mode = "dark"
            removed_option = "left"
            hide_on_blur = true
            auto_lock_minutes = 10
        "#;
        let parsed: AppSettings = toml::from_str(raw).expect("parse settings.toml");
        assert_eq!(parsed.theme_mode, ThemeMode::Dark);
        assert!(parsed.hide_on_blur);
        assert_eq!(parsed.auto_lock_minutes, 10);
        assert!(!parsed.check_for_updates);
    }

    #[test]
    fn playful_device_name_is_unique_two_word_friendly_label() {
        let a = generate_playful_device_name(&[1u8; 32]);
        let b = generate_playful_device_name(&[2u8; 32]);
        assert_eq!(a.split_whitespace().count(), 2);
        assert_eq!(b.split_whitespace().count(), 2);
        assert_ne!(a, b);
    }

    #[test]
    fn default_settings_keep_autostart_updates_and_mcp_writes_opt_in() {
        let defaults = AppSettings::default();
        assert!(!defaults.start_on_startup);
        assert!(!defaults.pin_expanded_window);
        assert!(!defaults.check_for_updates);
        assert!(!defaults.mcp_allow_writes);
        assert!(!defaults.mcp_http_enabled);
    }

    #[cfg(unix)]
    #[test]
    fn device_and_settings_files_use_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join(".aeronote")).expect("meta dir");
        DeviceIdentityConfig::load_or_create(dir.path(), DeviceKind::Desktop).expect("device");
        AppSettings::load_or_create(dir.path()).expect("settings");

        for name in ["device.toml", "settings.toml"] {
            let mode = fs::metadata(dir.path().join(".aeronote").join(name))
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "{name} should be 0600");
        }
    }
}
