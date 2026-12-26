use std::path::Path;

use aeronote_domain::{DomainError, DomainResult, NoteId};

/// Hard cap on any single image attachment (20 MiB), keeping attachments well under
/// the 32 MiB LAN sync frame cap.
pub const MAX_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;

/// Supported local image attachment formats detected strictly from magic bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttachmentFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
}

impl AttachmentFormat {
    /// Detects the image format from file magic bytes (never trusting file extensions alone).
    #[must_use]
    pub fn detect(bytes: &[u8]) -> Option<Self> {
        if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
            return Some(Self::Png);
        }
        if bytes.len() >= 3 && bytes[..3] == [0xFF, 0xD8, 0xFF] {
            return Some(Self::Jpeg);
        }
        if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            return Some(Self::Webp);
        }
        if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
            return Some(Self::Gif);
        }
        None
    }

    /// Parses a normalized extension (`png`, `jpg`, `jpeg`, `webp`, `gif`).
    #[must_use]
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "webp" => Some(Self::Webp),
            "gif" => Some(Self::Gif),
            _ => None,
        }
    }

    /// Canonical lowercase filename extension for this format.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
        }
    }

    /// Canonical MIME type for this format.
    #[must_use]
    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
        }
    }
}

/// Validates non-empty size, maximum attachment size, and magic-byte image format.
pub fn validate_attachment_bytes(bytes: &[u8]) -> DomainResult<AttachmentFormat> {
    if bytes.is_empty() {
        return Err(DomainError::InvalidInput(
            "Image attachment is empty".to_owned(),
        ));
    }
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(DomainError::InvalidInput(format!(
            "Image exceeds the {} MiB attachment limit",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        )));
    }
    AttachmentFormat::detect(bytes).ok_or_else(|| {
        DomainError::InvalidInput(
            "Unsupported image format (supported: PNG, JPEG, WebP, GIF)".to_owned(),
        )
    })
}

/// Deterministically derives a stable `NoteId` for tracking a public attachment file
/// (`attachments/<name>`) inside `sync_meta` across paired devices.
#[must_use]
pub fn public_attachment_sync_id(rel_path: &str) -> NoteId {
    let digest = blake3::derive_key("aeronote public attachment sync id v1", rel_path.as_bytes());
    let mut uuid_bytes = [0u8; 16];
    uuid_bytes.copy_from_slice(&digest[..16]);
    uuid_bytes[6] = (uuid_bytes[6] & 0x0f) | 0x40;
    uuid_bytes[8] = (uuid_bytes[8] & 0x3f) | 0x80;
    NoteId::from_uuid(uuid::Uuid::from_bytes(uuid_bytes))
}

/// Parses the `NoteId` from a canonical private attachment path (`private/attachments/<uuid>.enc`).
#[must_use]
pub fn parse_private_attachment_id(rel_path: &str) -> Option<NoteId> {
    let stem = rel_path
        .strip_prefix("private/attachments/")?
        .strip_suffix(".enc")?;
    if stem.contains(['/', '\\']) {
        return None;
    }
    stem.parse::<NoteId>().ok()
}

/// Validates and normalizes a Markdown image target into a safe vault-relative attachment path
/// (`attachments/<file>` or `private/attachments/<uuid>.enc`).
///
/// Tolerates `./` or a single `../` prefix (for archived notes edited in external tools), while
/// rejecting arbitrary filesystem traversal, absolute paths, and remote URLs.
#[must_use]
pub fn normalize_attachment_ref(raw: &str) -> Option<String> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() || trimmed.contains("://") || trimmed.starts_with('/') {
        return None;
    }
    let normalized = trimmed
        .strip_prefix("./")
        .or_else(|| trimmed.strip_prefix("../"))
        .unwrap_or(&trimmed);

    if let Some(name) = normalized.strip_prefix("attachments/") {
        if name.is_empty()
            || name.starts_with('.')
            || name.contains(['/', '\\'])
            || name.contains("..")
        {
            return None;
        }
        let ext = Path::new(name).extension()?.to_str()?;
        let _ = AttachmentFormat::from_extension(ext)?;
        return Some(format!("attachments/{name}"));
    }

    if let Some(id) = parse_private_attachment_id(normalized) {
        return Some(format!("private/attachments/{id}.enc"));
    }

    None
}

/// Returns `true` when `rel_path` is a canonical public attachment path (`attachments/<file>`).
#[must_use]
pub fn is_public_attachment_path(rel_path: &str) -> bool {
    normalize_attachment_ref(rel_path)
        .is_some_and(|n| n == rel_path && n.starts_with("attachments/"))
}

/// Returns `true` when `rel_path` is a canonical private attachment path (`private/attachments/<uuid>.enc`).
#[must_use]
pub fn is_private_attachment_path(rel_path: &str) -> bool {
    parse_private_attachment_id(rel_path).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_image_formats_by_magic_bytes() {
        assert_eq!(
            AttachmentFormat::detect(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0]),
            Some(AttachmentFormat::Png)
        );
        assert_eq!(
            AttachmentFormat::detect(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(AttachmentFormat::Jpeg)
        );
        assert_eq!(
            AttachmentFormat::detect(b"RIFF\x00\x00\x00\x00WEBPextra"),
            Some(AttachmentFormat::Webp)
        );
        assert_eq!(
            AttachmentFormat::detect(b"GIF89a\x01\x00"),
            Some(AttachmentFormat::Gif)
        );
        assert_eq!(AttachmentFormat::detect(b"<html>not an image"), None);
    }

    #[test]
    fn normalizes_only_safe_vault_attachment_paths() {
        assert_eq!(
            normalize_attachment_ref("attachments/abc123.png"),
            Some("attachments/abc123.png".to_owned())
        );
        assert_eq!(
            normalize_attachment_ref("../attachments/abc123.jpg"),
            Some("attachments/abc123.jpg".to_owned())
        );
        let id = NoteId::new_v7();
        assert_eq!(
            normalize_attachment_ref(&format!("private/attachments/{id}.enc")),
            Some(format!("private/attachments/{id}.enc"))
        );
        assert_eq!(normalize_attachment_ref("https://example.com/a.png"), None);
        assert_eq!(normalize_attachment_ref("/etc/passwd"), None);
        assert_eq!(normalize_attachment_ref("../../secret.png"), None);
        assert_eq!(normalize_attachment_ref("attachments/sub/a.png"), None);
        assert_eq!(normalize_attachment_ref("attachments/script.sh"), None);
    }
}
