#![deny(unsafe_code)]
#![deny(clippy::unwrap_used)]

//! Argon2id KDF, KEK/DEK key wrapping, and per-file XChaCha20-Poly1305 `.md.enc`
//! authenticated encryption for the `AeroNote` Private Vault.

pub mod envelope;
pub mod kdf;

pub use envelope::{
    ATTACHMENT_ENC_MAGIC, ATTACHMENT_ENC_VERSION, NOTE_ENC_HEADER_LEN, NOTE_ENC_MAGIC,
    NOTE_ENC_NONCE_LEN, NOTE_ENC_VERSION, decrypt_attachment_bytes, decrypt_note_bytes,
    encrypt_attachment_bytes, encrypt_note_bytes,
};
pub use kdf::{
    KdfParams, MAX_PIN_LEN, MIN_PIN_LEN, VAULT_KEY_MAGIC, VAULT_KEY_TOTAL_LEN, VAULT_KEY_VERSION,
    VaultDek, VaultKeyEnvelope, initialize_vault_key, rotate_vault_pin, unlock_vault_key,
    validate_pin,
};

#[cfg(test)]
mod tests {
    use aeronote_domain::{DomainError, NoteId, VaultCipher};

    use super::*;

    #[test]
    fn owasp_default_kdf_round_trip_and_encrypt_decrypt() {
        let (dek, vault_key) =
            initialize_vault_key("4829", KdfParams::owasp_default()).expect("init vault");
        assert_eq!(vault_key.len(), VAULT_KEY_TOTAL_LEN);

        let unlocked = unlock_vault_key("4829", &vault_key).expect("unlock vault");
        assert_eq!(dek.fingerprint(), unlocked.fingerprint());

        let note_id = NoteId::new_v7();
        let plaintext = b"---\nid: test\ntitle: Secret\n---\nTop secret markdown.";
        let enc = unlocked
            .encrypt_note(note_id, plaintext)
            .expect("encrypt note");
        assert_eq!(&enc[0..5], NOTE_ENC_MAGIC);
        assert_eq!(enc[5], NOTE_ENC_VERSION);

        let dec = unlocked.decrypt_note(note_id, &enc).expect("decrypt note");
        assert_eq!(dec, plaintext);
    }

    #[test]
    fn wrong_pin_and_kdf_downgrade_tampering_fail() {
        let (_dek, vault_key) =
            initialize_vault_key("9182", KdfParams::fast_for_tests()).expect("init vault");

        let wrong = unlock_vault_key("0000", &vault_key);
        assert!(matches!(wrong, Err(DomainError::InvalidPin)));

        // Tamper with memory_kib in header (AAD downgrade attack)
        let mut tampered_kdf = vault_key.clone();
        tampered_kdf[12] ^= 0x01;
        assert!(matches!(
            unlock_vault_key("9182", &tampered_kdf),
            Err(DomainError::InvalidPin)
        ));

        // Tamper with magic bytes
        let mut bad_magic = vault_key.clone();
        bad_magic[0] = b'X';
        assert!(matches!(
            unlock_vault_key("9182", &bad_magic),
            Err(DomainError::CorruptCiphertext(_))
        ));

        // Tamper with wrapped DEK tag
        let mut bad_tag = vault_key;
        let last = bad_tag.len() - 1;
        bad_tag[last] ^= 0xFF;
        assert!(matches!(
            unlock_vault_key("9182", &bad_tag),
            Err(DomainError::InvalidPin)
        ));
    }

    #[test]
    fn note_tamper_and_cross_note_swap_fail_authentication() {
        let (dek, _vault_key) =
            initialize_vault_key("1234", KdfParams::fast_for_tests()).expect("init vault");
        let id_a = NoteId::new_v7();
        let id_b = NoteId::new_v7();

        let enc_a = dek
            .encrypt_note(id_a, b"Private note A body")
            .expect("encrypt A");

        // Fresh nonce each write
        let enc_a_second = dek
            .encrypt_note(id_a, b"Private note A body")
            .expect("encrypt A twice");
        assert_ne!(enc_a, enc_a_second);

        // Swapping ciphertext from note A to note B must fail AAD check
        assert!(matches!(
            dek.decrypt_note(id_b, &enc_a),
            Err(DomainError::CorruptCiphertext(_))
        ));

        // Flipping a single bit in ciphertext fails Poly1305 tag
        let mut flipped_body = enc_a.clone();
        flipped_body[NOTE_ENC_HEADER_LEN] ^= 0x01;
        assert!(matches!(
            dek.decrypt_note(id_a, &flipped_body),
            Err(DomainError::CorruptCiphertext(_))
        ));

        // Flipping a bit in nonce fails
        let mut flipped_nonce = enc_a.clone();
        flipped_nonce[10] ^= 0x80;
        assert!(matches!(
            dek.decrypt_note(id_a, &flipped_nonce),
            Err(DomainError::CorruptCiphertext(_))
        ));

        // Truncated envelope fails
        assert!(matches!(
            dek.decrypt_note(id_a, &enc_a[..20]),
            Err(DomainError::CorruptCiphertext(_))
        ));
    }

    #[test]
    fn pin_rotation_preserves_dek_and_decrypts_existing_notes() {
        let (dek_old, vault_key_v1) =
            initialize_vault_key("1111", KdfParams::fast_for_tests()).expect("init");
        let note_id = NoteId::new_v7();
        let ciphertext = dek_old
            .encrypt_note(note_id, b"Survives PIN rotation")
            .expect("encrypt");

        let (dek_new, vault_key_v2) =
            rotate_vault_pin("1111", "876543", &vault_key_v1, KdfParams::fast_for_tests())
                .expect("rotate pin");

        assert_eq!(dek_old.fingerprint(), dek_new.fingerprint());
        assert_ne!(vault_key_v1, vault_key_v2);

        // Old PIN no longer unlocks rotated key
        assert!(matches!(
            unlock_vault_key("1111", &vault_key_v2),
            Err(DomainError::InvalidPin)
        ));

        // New PIN unlocks and decrypts previously encrypted note without re-encryption
        let unlocked = unlock_vault_key("876543", &vault_key_v2).expect("unlock rotated");
        let plaintext = unlocked
            .decrypt_note(note_id, &ciphertext)
            .expect("decrypt with rotated key");
        assert_eq!(plaintext, b"Survives PIN rotation");
    }

    #[test]
    fn attachment_encrypt_decrypt_round_trip_and_domain_separation() {
        let (dek, _vault_key) =
            initialize_vault_key("1234", KdfParams::fast_for_tests()).expect("init vault");
        let att_id = NoteId::new_v7();
        let other_id = NoteId::new_v7();
        let png_bytes = b"\x89PNG\r\n\x1a\nfake-png-payload";

        let enc = encrypt_attachment_bytes(&dek, att_id, "png", png_bytes).expect("encrypt");
        assert_eq!(&enc[0..5], ATTACHMENT_ENC_MAGIC);
        assert_eq!(enc[5], ATTACHMENT_ENC_VERSION);

        let (ext, dec) = decrypt_attachment_bytes(&dek, att_id, &enc).expect("decrypt");
        assert_eq!(ext, "png");
        assert_eq!(dec, png_bytes);

        // Cross-ID swap fails authentication
        assert!(matches!(
            decrypt_attachment_bytes(&dek, other_id, &enc),
            Err(DomainError::CorruptCiphertext(_))
        ));

        // Note ciphertext cannot be replayed as attachment
        let note_enc = encrypt_note_bytes(&dek, att_id, png_bytes).expect("note enc");
        assert!(matches!(
            decrypt_attachment_bytes(&dek, att_id, &note_enc),
            Err(DomainError::CorruptCiphertext(_))
        ));
    }

    #[test]
    fn debug_redacts_secret_dek() {
        let dek = VaultDek::from_raw_bytes([0xAB; 32]);
        assert_eq!(format!("{dek:?}"), "VaultDek([REDACTED])");
    }
}
