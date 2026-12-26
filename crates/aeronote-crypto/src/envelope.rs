use aeronote_domain::{DomainError, DomainResult, NoteId, VaultCipher};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

use crate::kdf::{VaultDek, fill_random};

/// Magic prefix of every `private/<note_id>.md.enc` encrypted note file.
pub const NOTE_ENC_MAGIC: &[u8; 5] = b"ANENC";
/// Current `.md.enc` envelope format version.
pub const NOTE_ENC_VERSION: u8 = 0x01;
/// Magic prefix of every `private/attachments/<id>.enc` encrypted attachment file.
pub const ATTACHMENT_ENC_MAGIC: &[u8; 5] = b"ANATT";
/// Current encrypted attachment envelope format version.
pub const ATTACHMENT_ENC_VERSION: u8 = 0x01;
/// Nonce size for XChaCha20-Poly1305 (192-bit / 24 bytes).
pub const NOTE_ENC_NONCE_LEN: usize = 24;
/// Fixed header length: `ANENC` / `ANATT` (5) + `version` (1) + `nonce` (24) = 30 bytes.
pub const NOTE_ENC_HEADER_LEN: usize = 5 + 1 + NOTE_ENC_NONCE_LEN;
/// Poly1305 authentication tag length (16 bytes).
pub const POLY1305_TAG_LEN: usize = 16;

/// Builds the 17-byte AAD (`note_id_bytes || version`) preventing ciphertext swapping
/// across different private note files.
#[inline]
fn build_note_aad(note_id: NoteId, version: u8) -> [u8; 17] {
    let mut aad = [0u8; 17];
    aad[0..16].copy_from_slice(note_id.as_bytes());
    aad[16] = version;
    aad
}

/// Builds a domain-separated 27-byte AAD (`"attachment" || attachment_id_bytes || version`)
/// preventing swapping ciphertext between attachments or replaying notes as attachments.
#[inline]
fn build_attachment_aad(attachment_id: NoteId, version: u8) -> [u8; 27] {
    let mut aad = [0u8; 27];
    aad[0..10].copy_from_slice(b"attachment");
    aad[10..26].copy_from_slice(attachment_id.as_bytes());
    aad[26] = version;
    aad
}

/// Encrypts a full UTF-8 Markdown document (frontmatter + body) into the canonical
/// `ANENC` v1 per-file authenticated ciphertext envelope.
pub fn encrypt_note_bytes(
    dek: &VaultDek,
    note_id: NoteId,
    plaintext: &[u8],
) -> DomainResult<Vec<u8>> {
    let mut nonce_bytes = [0u8; NOTE_ENC_NONCE_LEN];
    fill_random(&mut nonce_bytes)?;

    let aad = build_note_aad(note_id, NOTE_ENC_VERSION);
    let cipher = XChaCha20Poly1305::new(dek.as_bytes().into());
    let nonce = XNonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| DomainError::CryptoFailure("note AEAD encryption failed".to_owned()))?;

    let mut out = Vec::with_capacity(NOTE_ENC_HEADER_LEN + ciphertext.len());
    out.extend_from_slice(NOTE_ENC_MAGIC);
    out.push(NOTE_ENC_VERSION);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Authenticates and decrypts an `ANENC` v1 `.md.enc` envelope bound to `note_id`.
pub fn decrypt_note_bytes(
    dek: &VaultDek,
    note_id: NoteId,
    envelope: &[u8],
) -> DomainResult<Vec<u8>> {
    if envelope.len() < NOTE_ENC_HEADER_LEN + POLY1305_TAG_LEN {
        return Err(DomainError::CorruptCiphertext(
            "encrypted note envelope is truncated".to_owned(),
        ));
    }
    if &envelope[0..5] != NOTE_ENC_MAGIC {
        return Err(DomainError::CorruptCiphertext(
            "invalid .md.enc magic header".to_owned(),
        ));
    }
    let version = envelope[5];
    if version != NOTE_ENC_VERSION {
        return Err(DomainError::CorruptCiphertext(format!(
            "unsupported .md.enc version: {version}"
        )));
    }
    let mut nonce_bytes = [0u8; NOTE_ENC_NONCE_LEN];
    nonce_bytes.copy_from_slice(&envelope[6..NOTE_ENC_HEADER_LEN]);
    let ciphertext = &envelope[NOTE_ENC_HEADER_LEN..];

    let aad = build_note_aad(note_id, version);
    let cipher = XChaCha20Poly1305::new(dek.as_bytes().into());
    let nonce = XNonce::from(nonce_bytes);
    cipher
        .decrypt(
            &nonce,
            Payload {
                msg: ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| {
            DomainError::CorruptCiphertext(
                "AEAD authentication tag mismatch or note ID swap detected".to_owned(),
            )
        })
}

/// Encrypts a private image attachment (packing its normalized extension inside the
/// AEAD plaintext so neither content nor format leaks on disk) into an `ANATT` v1 envelope.
pub fn encrypt_attachment_bytes(
    dek: &VaultDek,
    attachment_id: NoteId,
    ext: &str,
    raw_bytes: &[u8],
) -> DomainResult<Vec<u8>> {
    let ext_bytes = ext.as_bytes();
    if ext_bytes.is_empty() || ext_bytes.len() > 16 || !ext_bytes.is_ascii() {
        return Err(DomainError::InvalidInput(format!(
            "invalid attachment extension: {ext}"
        )));
    }
    let ext_len = u8::try_from(ext_bytes.len())
        .map_err(|_| DomainError::InvalidInput("attachment extension too long".to_owned()))?;
    let mut plaintext = Vec::with_capacity(1 + ext_bytes.len() + raw_bytes.len());
    plaintext.push(ext_len);
    plaintext.extend_from_slice(ext_bytes);
    plaintext.extend_from_slice(raw_bytes);

    let mut nonce_bytes = [0u8; NOTE_ENC_NONCE_LEN];
    fill_random(&mut nonce_bytes)?;

    let aad = build_attachment_aad(attachment_id, ATTACHMENT_ENC_VERSION);
    let cipher = XChaCha20Poly1305::new(dek.as_bytes().into());
    let nonce = XNonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: &plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| DomainError::CryptoFailure("attachment AEAD encryption failed".to_owned()))?;

    let mut out = Vec::with_capacity(NOTE_ENC_HEADER_LEN + ciphertext.len());
    out.extend_from_slice(ATTACHMENT_ENC_MAGIC);
    out.push(ATTACHMENT_ENC_VERSION);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Authenticates and decrypts an `ANATT` v1 `private/attachments/<id>.enc` envelope,
/// returning `(normalized_ext, raw_image_bytes)`.
pub fn decrypt_attachment_bytes(
    dek: &VaultDek,
    attachment_id: NoteId,
    envelope: &[u8],
) -> DomainResult<(String, Vec<u8>)> {
    if envelope.len() < NOTE_ENC_HEADER_LEN + POLY1305_TAG_LEN {
        return Err(DomainError::CorruptCiphertext(
            "encrypted attachment envelope is truncated".to_owned(),
        ));
    }
    if &envelope[0..5] != ATTACHMENT_ENC_MAGIC {
        return Err(DomainError::CorruptCiphertext(
            "invalid attachment magic header".to_owned(),
        ));
    }
    let version = envelope[5];
    if version != ATTACHMENT_ENC_VERSION {
        return Err(DomainError::CorruptCiphertext(format!(
            "unsupported attachment version: {version}"
        )));
    }
    let mut nonce_bytes = [0u8; NOTE_ENC_NONCE_LEN];
    nonce_bytes.copy_from_slice(&envelope[6..NOTE_ENC_HEADER_LEN]);
    let ciphertext = &envelope[NOTE_ENC_HEADER_LEN..];

    let aad = build_attachment_aad(attachment_id, version);
    let cipher = XChaCha20Poly1305::new(dek.as_bytes().into());
    let nonce = XNonce::from(nonce_bytes);
    let plaintext = cipher
        .decrypt(
            &nonce,
            Payload {
                msg: ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| {
            DomainError::CorruptCiphertext(
                "attachment AEAD authentication failed or ID swap detected".to_owned(),
            )
        })?;
    let Some(&ext_len_u8) = plaintext.first() else {
        return Err(DomainError::CorruptCiphertext(
            "empty decrypted attachment payload".to_owned(),
        ));
    };
    let ext_len = usize::from(ext_len_u8);
    if ext_len == 0 || plaintext.len() < 1 + ext_len {
        return Err(DomainError::CorruptCiphertext(
            "corrupt decrypted attachment header".to_owned(),
        ));
    }
    let ext = std::str::from_utf8(&plaintext[1..=ext_len])
        .map_err(|_| DomainError::CorruptCiphertext("non-UTF-8 attachment extension".to_owned()))?
        .to_owned();
    let data = plaintext[1 + ext_len..].to_vec();
    Ok((ext, data))
}

impl VaultCipher for VaultDek {
    fn encrypt_note(&self, note_id: NoteId, plaintext: &[u8]) -> DomainResult<Vec<u8>> {
        encrypt_note_bytes(self, note_id, plaintext)
    }

    fn decrypt_note(&self, note_id: NoteId, ciphertext: &[u8]) -> DomainResult<Vec<u8>> {
        decrypt_note_bytes(self, note_id, ciphertext)
    }
}
