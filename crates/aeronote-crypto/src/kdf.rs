use std::fmt;

use aeronote_domain::{DomainError, DomainResult};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// Magic header for `private/vault.key`.
pub const VAULT_KEY_MAGIC: &[u8; 5] = b"LNKEY";
/// Current `vault.key` binary envelope version.
pub const VAULT_KEY_VERSION: u8 = 0x01;
/// Minimum accepted PIN/passphrase character count.
pub const MIN_PIN_LEN: usize = 4;
/// Maximum accepted PIN/passphrase character count.
pub const MAX_PIN_LEN: usize = 128;

const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;
const DEK_LEN: usize = 32;
const WRAPPED_DEK_LEN: usize = DEK_LEN + 16; // 32-byte key + 16-byte Poly1305 tag
const AAD_HEADER_LEN: usize = 5 + 1 + 4 + 4 + 4 + 4 + SALT_LEN; // 38 bytes
/// Exact serialized length of a v1 `private/vault.key` file.
pub const VAULT_KEY_TOTAL_LEN: usize = AAD_HEADER_LEN + NONCE_LEN + WRAPPED_DEK_LEN; // 110 bytes

/// Explicit Argon2id key-derivation parameters persisted in `private/vault.key`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    /// Argon2 version (`0x13` = v19).
    pub argon2_version: u32,
    /// Memory cost in KiB (OWASP default: `65536` = 64 MiB).
    pub memory_kib: u32,
    /// Time cost / iterations (OWASP default: `3`).
    pub time_cost: u32,
    /// Parallelism lanes (OWASP default: `1`).
    pub parallelism: u32,
}

impl KdfParams {
    /// Explicit OWASP Argon2id defaults specified in `docs/ARCHITECTURE.md` Section 4:
    /// `m = 65536 KiB`, `t = 3`, `p = 1`, `v = 0x13`.
    #[must_use]
    pub const fn owasp_default() -> Self {
        Self {
            argon2_version: 0x13,
            memory_kib: 65_536,
            time_cost: 3,
            parallelism: 1,
        }
    }

    /// Lightweight Argon2id parameters strictly for unit/integration tests.
    #[cfg(any(test, feature = "test-kdf"))]
    #[must_use]
    pub const fn fast_for_tests() -> Self {
        Self {
            argon2_version: 0x13,
            memory_kib: 1_024,
            time_cost: 1,
            parallelism: 1,
        }
    }

    fn to_argon2(self) -> DomainResult<Argon2<'static>> {
        let version = match self.argon2_version {
            0x10 => Version::V0x10,
            0x13 => Version::V0x13,
            other => {
                return Err(DomainError::CorruptCiphertext(format!(
                    "unsupported Argon2 version: 0x{other:x}"
                )));
            }
        };
        let params = Params::new(self.memory_kib, self.time_cost, self.parallelism, Some(32))
            .map_err(|e| DomainError::CryptoFailure(format!("invalid Argon2id params: {e}")))?;
        Ok(Argon2::new(Algorithm::Argon2id, version, params))
    }
}

/// Decoded metadata header from `private/vault.key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultKeyEnvelope {
    /// Format version (`0x01`).
    pub version: u8,
    /// Explicit Argon2id parameters stored in the file.
    pub kdf: KdfParams,
    /// 16-byte CSPRNG salt.
    pub salt: [u8; SALT_LEN],
    /// 24-byte CSPRNG XChaCha20-Poly1305 wrap nonce.
    pub wrap_nonce: [u8; NONCE_LEN],
    /// 48-byte AEAD-wrapped 256-bit DEK.
    pub wrapped_dek: [u8; WRAPPED_DEK_LEN],
}

impl VaultKeyEnvelope {
    /// Serializes the envelope into its canonical 110-byte representation.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(VAULT_KEY_TOTAL_LEN);
        out.extend_from_slice(&self.aad_bytes());
        out.extend_from_slice(&self.wrap_nonce);
        out.extend_from_slice(&self.wrapped_dek);
        out
    }

    /// Parses and structurally validates a serialized `private/vault.key` file.
    pub fn from_bytes(bytes: &[u8]) -> DomainResult<Self> {
        if bytes.len() != VAULT_KEY_TOTAL_LEN {
            return Err(DomainError::CorruptCiphertext(format!(
                "invalid vault.key length: expected {VAULT_KEY_TOTAL_LEN}, got {}",
                bytes.len()
            )));
        }
        if &bytes[0..5] != VAULT_KEY_MAGIC {
            return Err(DomainError::CorruptCiphertext(
                "invalid vault.key magic header".to_owned(),
            ));
        }
        let version = bytes[5];
        if version != VAULT_KEY_VERSION {
            return Err(DomainError::CorruptCiphertext(format!(
                "unsupported vault.key version: {version}"
            )));
        }
        let argon2_version = u32::from_be_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]);
        let memory_kib = u32::from_be_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]);
        let time_cost = u32::from_be_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
        let parallelism = u32::from_be_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);

        let mut salt = [0u8; SALT_LEN];
        salt.copy_from_slice(&bytes[22..38]);
        let mut wrap_nonce = [0u8; NONCE_LEN];
        wrap_nonce.copy_from_slice(&bytes[38..62]);
        let mut wrapped_dek = [0u8; WRAPPED_DEK_LEN];
        wrapped_dek.copy_from_slice(&bytes[62..110]);

        Ok(Self {
            version,
            kdf: KdfParams {
                argon2_version,
                memory_kib,
                time_cost,
                parallelism,
            },
            salt,
            wrap_nonce,
            wrapped_dek,
        })
    }

    /// Associated data binding the magic, version, KDF parameters, and salt to the wrapped DEK.
    fn aad_bytes(&self) -> [u8; AAD_HEADER_LEN] {
        let mut aad = [0u8; AAD_HEADER_LEN];
        aad[0..5].copy_from_slice(VAULT_KEY_MAGIC);
        aad[5] = self.version;
        aad[6..10].copy_from_slice(&self.kdf.argon2_version.to_be_bytes());
        aad[10..14].copy_from_slice(&self.kdf.memory_kib.to_be_bytes());
        aad[14..18].copy_from_slice(&self.kdf.time_cost.to_be_bytes());
        aad[18..22].copy_from_slice(&self.kdf.parallelism.to_be_bytes());
        aad[22..38].copy_from_slice(&self.salt);
        aad
    }
}

/// 256-bit Vault Data Encryption Key held strictly in zeroizing memory while unlocked.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct VaultDek {
    key: [u8; DEK_LEN],
}

impl fmt::Debug for VaultDek {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VaultDek([REDACTED])")
    }
}

impl VaultDek {
    /// Generates a fresh 256-bit DEK from OS CSPRNG.
    pub fn generate() -> DomainResult<Self> {
        let mut key = [0u8; DEK_LEN];
        fill_random(&mut key)?;
        Ok(Self { key })
    }

    /// Constructs a `VaultDek` from raw 32-byte key material (e.g. unwrapped via Android Keystore).
    #[must_use]
    pub const fn from_raw_bytes(key: [u8; DEK_LEN]) -> Self {
        Self { key }
    }

    /// Returns a reference to the 32-byte key material.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; DEK_LEN] {
        &self.key
    }

    /// Derives a one-way BLAKE3 key fingerprint so paired devices can confirm they
    /// share the same vault key without exposing the DEK itself.
    #[must_use]
    pub fn fingerprint(&self) -> [u8; 32] {
        blake3::derive_key("aeronote private vault dek fingerprint v1", &self.key)
    }

    /// Wraps this DEK under a user PIN/passphrase using Argon2id + XChaCha20-Poly1305.
    ///
    /// Changing a user's PIN calls this method to produce a new `private/vault.key`
    /// instantaneously without re-encrypting any `.md.enc` note files.
    pub fn wrap_with_pin(&self, pin: &str, kdf: KdfParams) -> DomainResult<VaultKeyEnvelope> {
        validate_pin(pin)?;
        let mut salt = [0u8; SALT_LEN];
        fill_random(&mut salt)?;
        let mut wrap_nonce = [0u8; NONCE_LEN];
        fill_random(&mut wrap_nonce)?;

        let kek = derive_kek(pin, &salt, kdf)?;

        let mut envelope = VaultKeyEnvelope {
            version: VAULT_KEY_VERSION,
            kdf,
            salt,
            wrap_nonce,
            wrapped_dek: [0u8; WRAPPED_DEK_LEN],
        };
        let aad = envelope.aad_bytes();
        let cipher = XChaCha20Poly1305::new((&*kek).into());
        let nonce = XNonce::from(wrap_nonce);
        let ciphertext = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: &self.key,
                    aad: &aad,
                },
            )
            .map_err(|_| DomainError::CryptoFailure("failed to wrap vault DEK".to_owned()))?;
        if ciphertext.len() != WRAPPED_DEK_LEN {
            return Err(DomainError::CryptoFailure(
                "unexpected wrapped DEK ciphertext size".to_owned(),
            ));
        }
        envelope.wrapped_dek.copy_from_slice(&ciphertext);
        Ok(envelope)
    }

    /// Unwraps a `VaultDek` from a serialized `private/vault.key` using `pin`.
    ///
    /// The derived KEK is zeroized immediately before returning.
    pub fn unwrap_from_envelope(pin: &str, envelope: &VaultKeyEnvelope) -> DomainResult<Self> {
        validate_pin(pin)?;
        let kek = derive_kek(pin, &envelope.salt, envelope.kdf)?;
        let aad = envelope.aad_bytes();
        let cipher = XChaCha20Poly1305::new((&*kek).into());
        let nonce = XNonce::from(envelope.wrap_nonce);
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(
                    &nonce,
                    Payload {
                        msg: &envelope.wrapped_dek,
                        aad: &aad,
                    },
                )
                .map_err(|_| DomainError::InvalidPin)?,
        );
        if plaintext.len() != DEK_LEN {
            return Err(DomainError::CorruptCiphertext(
                "unwrapped DEK has invalid length".to_owned(),
            ));
        }
        let mut key = [0u8; DEK_LEN];
        key.copy_from_slice(&plaintext);
        Ok(Self { key })
    }
}

/// Creates a fresh Private Vault key pair (`VaultDek` + serialized `vault.key` bytes).
pub fn initialize_vault_key(pin: &str, kdf: KdfParams) -> DomainResult<(VaultDek, Vec<u8>)> {
    let dek = VaultDek::generate()?;
    let envelope = dek.wrap_with_pin(pin, kdf)?;
    Ok((dek, envelope.to_bytes()))
}

/// Unlocks a Private Vault from raw `vault.key` bytes and the user's PIN.
pub fn unlock_vault_key(pin: &str, vault_key_bytes: &[u8]) -> DomainResult<VaultDek> {
    let envelope = VaultKeyEnvelope::from_bytes(vault_key_bytes)?;
    VaultDek::unwrap_from_envelope(pin, &envelope)
}

/// Rotates the Private Vault PIN instantaneously by unwrapping the DEK with `old_pin`
/// and re-wrapping the exact same DEK with `new_pin` and a fresh salt + nonce.
pub fn rotate_vault_pin(
    old_pin: &str,
    new_pin: &str,
    vault_key_bytes: &[u8],
    new_kdf: KdfParams,
) -> DomainResult<(VaultDek, Vec<u8>)> {
    validate_pin(new_pin)?;
    let dek = unlock_vault_key(old_pin, vault_key_bytes)?;
    let new_envelope = dek.wrap_with_pin(new_pin, new_kdf)?;
    Ok((dek, new_envelope.to_bytes()))
}

/// Validates PIN / passphrase length rules.
pub fn validate_pin(pin: &str) -> DomainResult<()> {
    let len = pin.chars().count();
    if !(MIN_PIN_LEN..=MAX_PIN_LEN).contains(&len) {
        return Err(DomainError::InvalidInput(format!(
            "PIN must be between {MIN_PIN_LEN} and {MAX_PIN_LEN} characters"
        )));
    }
    Ok(())
}

/// Derives a 256-bit KEK in a zeroizing buffer via Argon2id.
fn derive_kek(
    pin: &str,
    salt: &[u8; SALT_LEN],
    kdf: KdfParams,
) -> DomainResult<Zeroizing<[u8; 32]>> {
    let argon2 = kdf.to_argon2()?;
    let mut kek = Zeroizing::new([0u8; 32]);
    argon2
        .hash_password_into(pin.as_bytes(), salt, kek.as_mut())
        .map_err(|e| DomainError::CryptoFailure(format!("Argon2id derivation failed: {e}")))?;
    Ok(kek)
}

/// Fills a slice with cryptographically secure random bytes from the OS CSPRNG.
pub(crate) fn fill_random(dest: &mut [u8]) -> DomainResult<()> {
    getrandom::fill(dest).map_err(|e| DomainError::CryptoFailure(format!("OS CSPRNG failure: {e}")))
}
