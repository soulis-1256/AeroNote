use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::DomainError;

/// Globally unique, time-ordered note identifier backed by `UUIDv7`.
///
/// Renaming a `.md` file externally preserves its `NoteId` in YAML frontmatter
/// so LAN sync, links, and conflict tracking remain intact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NoteId(Uuid);

impl NoteId {
    /// Generates a fresh time-ordered `UUIDv7`.
    #[must_use]
    pub fn new_v7() -> Self {
        Self(Uuid::now_v7())
    }

    /// Wraps an existing `Uuid`.
    #[must_use]
    pub const fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }

    /// Returns the underlying `Uuid`.
    #[must_use]
    pub const fn as_uuid(&self) -> Uuid {
        self.0
    }

    /// Returns the 16 raw big-endian bytes of the UUID (used in AEAD AAD).
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        self.0.as_bytes()
    }

    /// Deterministically maps a note to an 8-bit OKLCH hue slot (`0..=255`).
    ///
    /// Hashing the random entropy tail of `UUIDv7` spreads notes evenly around the
    /// full hue wheel while staying invariant across renames and LAN sync.
    #[must_use]
    pub fn orbit_tile_index(&self) -> u8 {
        let bytes = self.0.as_bytes();
        let mut hash: u32 = 0x811c_9dc5;
        for &byte in &bytes[6..] {
            hash ^= u32::from(byte);
            hash = hash.wrapping_mul(0x0100_0193);
        }
        #[allow(clippy::cast_possible_truncation)]
        let idx = ((hash ^ (hash >> 16)) & 0xff) as u8;
        idx
    }
}

impl fmt::Display for NoteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.hyphenated())
    }
}

impl FromStr for NoteId {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s.trim())
            .map(Self)
            .map_err(|_| DomainError::InvalidNoteId(s.to_owned()))
    }
}

/// Cryptographic Ed25519 peer identity (`iroh` `EndpointId` hex/z32 string).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PeerId(String);

impl PeerId {
    /// Creates a validated `PeerId`.
    pub fn new(raw: impl Into<String>) -> Result<Self, DomainError> {
        let s = raw.into().trim().to_owned();
        if s.is_empty() {
            return Err(DomainError::InvalidInput(
                "peer id must not be empty".to_owned(),
            ));
        }
        Ok(Self(s))
    }

    /// Returns the full string representation of the peer's public key ID.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns a compact display fingerprint (e.g. `4C:91:A2`).
    #[must_use]
    pub fn short_fingerprint(&self) -> String {
        let upper: String = self
            .0
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(6)
            .map(|c| c.to_ascii_uppercase())
            .collect();
        match upper.len() {
            0..=2 => upper,
            3..=4 => format!("{}:{}", &upper[..2], &upper[2..]),
            _ => format!("{}:{}:{}", &upper[..2], &upper[2..4], &upper[4..6]),
        }
    }

    /// Derives a deterministic 64-bit node tie-breaker prefix for HLC ordering.
    #[must_use]
    pub fn hlc_node_prefix(&self) -> u64 {
        // FNV-1a 64-bit over peer public key bytes (pure, zero external deps in domain).
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in self.0.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash
    }
}

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Converts a note title into a safe, Obsidian-compatible filesystem slug (without `.md`).
///
/// Unicode-aware lowercasing,
/// collapsing runs of non-alphanumeric characters to `-`, trimming edge hyphens,
/// and falling back to `"untitled"`.
#[must_use]
pub fn slugify_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len().min(96));
    let mut prev_hyphen = true;
    for ch in title.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_hyphen = false;
        } else if !prev_hyphen {
            out.push('-');
            prev_hyphen = true;
        }
        if out.len() >= 96 {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "untitled".to_owned()
    } else {
        out
    }
}

/// Normalizes a single tag string: trims whitespace, strips leading `#`, lowercases,
/// collapses internal whitespace into `-`. Returns `None` if empty after normalization.
#[must_use]
pub fn normalize_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#').trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(trimmed.len());
    let mut in_space = false;
    for ch in trimmed.chars().flat_map(char::to_lowercase) {
        if ch.is_whitespace() {
            if !in_space && !out.is_empty() {
                out.push('-');
                in_space = true;
            }
        } else if ch != ',' {
            out.push(ch);
            in_space = false;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Normalizes and deduplicates a list of tags while preserving first-seen order.
#[must_use]
pub fn normalize_tags<I, S>(tags: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out = Vec::new();
    for raw in tags {
        if let Some(tag) = normalize_tag(raw.as_ref())
            && !out.contains(&tag)
        {
            out.push(tag);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_matches_unicode_and_fallback_rules() {
        assert_eq!(
            slugify_title("Hyprland workspace rules"),
            "hyprland-workspace-rules"
        );
        assert_eq!(slugify_title("Film log · roll 08"), "film-log-roll-08");
        assert_eq!(slugify_title("   !!!   "), "untitled");
        assert_eq!(slugify_title(""), "untitled");
        assert_eq!(slugify_title("Café & Résumé"), "café-résumé");
    }

    #[test]
    fn note_id_round_trips_and_tile_index_is_deterministic() {
        let id = NoteId::new_v7();
        let parsed: NoteId = id.to_string().parse().expect("valid uuid");
        assert_eq!(id, parsed);
        assert_eq!(id.orbit_tile_index(), parsed.orbit_tile_index());
    }

    #[test]
    fn normalize_tags_strips_hashes_and_deduplicates() {
        let tags = normalize_tags(["#Linux", "  hyprland ", "linux", "My Tag", "###"]);
        assert_eq!(tags, vec!["linux", "hyprland", "my-tag"]);
    }
}
