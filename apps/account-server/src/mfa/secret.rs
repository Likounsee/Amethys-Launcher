//! Authenticated encryption and generation for TOTP secrets.
//!
//! The 256-bit key is supplied by the deployment secret manager, never by
//! PostgreSQL. Ciphertexts are bound to their credential UUID using AEAD AAD,
//! preventing a valid encrypted secret from being copied to another row.

use std::collections::BTreeMap;

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

const FORMAT_VERSION: u8 = 1;
const NONCE_LEN: usize = 24;
const SECRET_LEN: usize = 20;
const AAD_PREFIX: &[u8] = b"amethys/account/totp/v1/";

#[derive(Debug, Error)]
pub enum SecretError {
    #[error("cryptographic random number generation failed")]
    Random,
    #[error("encrypted TOTP secret has an unsupported or malformed format")]
    InvalidCiphertext,
    #[error("TOTP secret authentication failed")]
    Authentication,
    #[error("TOTP secret encryption failed")]
    Encryption,
    #[error("TOTP encryption key version is unknown")]
    UnknownKeyVersion,
    #[error("TOTP encryption key version is invalid")]
    InvalidKeyVersion,
    #[error("TOTP encryption key version is duplicated")]
    DuplicateKeyVersion,
    #[error("active TOTP encryption key is missing")]
    MissingActiveKey,
}

/// A versioned application encryption key.
///
/// Construct this from a secret manager or environment-injected secret.
/// Never serialize this type, log it, or store it in the account database.
pub struct TotpSecretKey {
    version: String,
    key: Zeroizing<[u8; 32]>,
}

impl TotpSecretKey {
    pub fn new(version: impl Into<String>, key: [u8; 32]) -> Self {
        Self {
            version: version.into(),
            key: Zeroizing::new(key),
        }
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    /// Generate a 160-bit secret using the operating system CSPRNG.
    /// Returns both raw bytes for TOTP and an unpadded Base32 value for setup.
    pub fn generate_secret() -> Result<(Zeroizing<Vec<u8>>, String), SecretError> {
        let mut secret = Zeroizing::new(vec![0_u8; SECRET_LEN]);
        getrandom::fill(secret.as_mut_slice()).map_err(|_| SecretError::Random)?;
        let encoded = BASE32_NOPAD.encode(secret.as_slice());
        Ok((secret, encoded))
    }

    /// Encrypt a secret and bind it to its owning MFA credential.
    /// Stored format: format-version || 24-byte nonce || AEAD ciphertext/tag.
    pub fn encrypt(&self, credential_id: Uuid, plaintext: &[u8]) -> Result<Vec<u8>, SecretError> {
        self.encrypt_with_context(&associated_data(credential_id), plaintext)
    }

    /// Encrypt arbitrary short-lived application material with explicit,
    /// domain-separated AEAD associated data.
    pub fn encrypt_with_context(
        &self,
        aad: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>, SecretError> {
        if plaintext.is_empty() || aad.is_empty() {
            return Err(SecretError::InvalidCiphertext);
        }

        let cipher = XChaCha20Poly1305::new_from_slice(self.key.as_slice())
            .map_err(|_| SecretError::Encryption)?;
        let mut nonce = [0_u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| SecretError::Random)?;
        let ciphertext = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .map_err(|_| SecretError::Encryption)?;

        let mut output = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
        output.push(FORMAT_VERSION);
        output.extend_from_slice(&nonce);
        output.extend_from_slice(&ciphertext);
        Ok(output)
    }

    /// Decrypt only when the ciphertext authenticates for this credential ID.
    pub fn decrypt(
        &self,
        credential_id: Uuid,
        encrypted: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        if encrypted.len() <= 1 + NONCE_LEN + 16 || encrypted[0] != FORMAT_VERSION {
            return Err(SecretError::InvalidCiphertext);
        }

        self.decrypt_with_context(&associated_data(credential_id), encrypted)
    }

    /// Decrypt arbitrary application material only with its original context.
    pub fn decrypt_with_context(
        &self,
        aad: &[u8],
        encrypted: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        if aad.is_empty() || encrypted.len() <= 1 + NONCE_LEN + 16 || encrypted[0] != FORMAT_VERSION
        {
            return Err(SecretError::InvalidCiphertext);
        }

        let cipher = XChaCha20Poly1305::new_from_slice(self.key.as_slice())
            .map_err(|_| SecretError::Authentication)?;
        let nonce = XNonce::from_slice(&encrypted[1..1 + NONCE_LEN]);
        let plaintext = cipher
            .decrypt(
                nonce,
                Payload {
                    msg: &encrypted[1 + NONCE_LEN..],
                    aad,
                },
            )
            .map_err(|_| SecretError::Authentication)?;

        Ok(Zeroizing::new(plaintext))
    }
}

/// In-memory key ring supporting gradual encryption-key rotation.
///
/// Keep old keys available until every ciphertext using their version has
/// been re-encrypted. The active key is used only for new enrollments.
pub struct TotpKeyRing {
    active_version: String,
    keys: BTreeMap<String, TotpSecretKey>,
}

impl TotpKeyRing {
    pub fn new(
        active_version: impl Into<String>,
        keys: impl IntoIterator<Item = TotpSecretKey>,
    ) -> Result<Self, SecretError> {
        let active_version = active_version.into();
        if !valid_key_version(&active_version) {
            return Err(SecretError::InvalidKeyVersion);
        }

        let mut indexed = BTreeMap::new();
        for key in keys {
            let version = key.version().to_owned();
            if !valid_key_version(&version) {
                return Err(SecretError::InvalidKeyVersion);
            }
            if indexed.insert(version, key).is_some() {
                return Err(SecretError::DuplicateKeyVersion);
            }
        }

        if !indexed.contains_key(&active_version) {
            return Err(SecretError::MissingActiveKey);
        }

        Ok(Self {
            active_version,
            keys: indexed,
        })
    }

    pub fn active_version(&self) -> &str {
        &self.active_version
    }

    /// Encrypt with the active key and return its version for database storage.
    pub fn encrypt(
        &self,
        credential_id: Uuid,
        plaintext: &[u8],
    ) -> Result<(String, Vec<u8>), SecretError> {
        let key = self
            .keys
            .get(&self.active_version)
            .ok_or(SecretError::MissingActiveKey)?;
        let ciphertext = key.encrypt(credential_id, plaintext)?;
        Ok((self.active_version.clone(), ciphertext))
    }

    /// Decrypt using the exact key version recorded alongside the ciphertext.
    pub fn decrypt(
        &self,
        key_version: &str,
        credential_id: Uuid,
        ciphertext: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        let key = self
            .keys
            .get(key_version)
            .ok_or(SecretError::UnknownKeyVersion)?;
        key.decrypt(credential_id, ciphertext)
    }

    /// Keyed proof digest for low-entropy one-time codes.
    /// Domain separation prevents this MAC from being reused across protocols.
    pub fn mac_with_context(
        &self,
        context: &[u8],
        message: &[u8],
    ) -> Result<[u8; 32], SecretError> {
        let key = self
            .keys
            .get(&self.active_version)
            .ok_or(SecretError::MissingActiveKey)?;
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key.key.as_slice())
            .map_err(|_| SecretError::Authentication)?;
        mac.update(context);
        mac.update(&[0]);
        mac.update(message);
        Ok(mac.finalize().into_bytes().into())
    }

    /// Encrypt a short-lived receipt using the active key and caller-supplied AAD.
    pub fn encrypt_with_context(
        &self,
        context: &[u8],
        plaintext: &[u8],
    ) -> Result<(String, Vec<u8>), SecretError> {
        let key = self
            .keys
            .get(&self.active_version)
            .ok_or(SecretError::MissingActiveKey)?;
        Ok((
            self.active_version.clone(),
            key.encrypt_with_context(context, plaintext)?,
        ))
    }

    /// Decrypt a receipt with its recorded key version and exact AAD context.
    pub fn decrypt_with_context(
        &self,
        key_version: &str,
        context: &[u8],
        ciphertext: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        let key = self
            .keys
            .get(key_version)
            .ok_or(SecretError::UnknownKeyVersion)?;
        key.decrypt_with_context(context, ciphertext)
    }
}

fn valid_key_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 64
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn associated_data(credential_id: Uuid) -> Vec<u8> {
    let mut aad = Vec::with_capacity(AAD_PREFIX.len() + 16);
    aad.extend_from_slice(AAD_PREFIX);
    aad.extend_from_slice(credential_id.as_bytes());
    aad
}

#[cfg(test)]
mod tests {
    use super::{SecretError, TotpKeyRing, TotpSecretKey};
    use uuid::Uuid;

    fn test_key() -> TotpSecretKey {
        TotpSecretKey::new("test-v1", [0x42; 32])
    }

    #[test]
    fn key_ring_encrypts_with_active_key_and_keeps_old_keys_for_decryption() {
        let old_ring = TotpKeyRing::new("key-v1", [TotpSecretKey::new("key-v1", [0x11; 32])])
            .expect("valid old key ring");
        let credential_id = Uuid::new_v4();
        let (old_version, old_ciphertext) = old_ring
            .encrypt(credential_id, b"rotating secret")
            .expect("old key encrypts");

        let rotated_ring = TotpKeyRing::new(
            "key-v2",
            [
                TotpSecretKey::new("key-v1", [0x11; 32]),
                TotpSecretKey::new("key-v2", [0x22; 32]),
            ],
        )
        .expect("rotated key ring");
        let plaintext = rotated_ring
            .decrypt(&old_version, credential_id, &old_ciphertext)
            .expect("old ciphertext remains decryptable");
        assert_eq!(plaintext.as_slice(), b"rotating secret");

        let (new_version, _) = rotated_ring
            .encrypt(credential_id, b"new secret")
            .expect("active key encrypts");
        assert_eq!(new_version, "key-v2");
    }

    #[test]
    fn refresh_receipts_remain_decryptable_across_key_rotation() {
        let old_ring = TotpKeyRing::new("key-v1", [TotpSecretKey::new("key-v1", [0x11; 32])])
            .expect("valid old key ring");
        let context = b"amethys/account/refresh-receipt/v1";
        let (version, ciphertext) = old_ring
            .encrypt_with_context(context, b"encrypted refresh response")
            .expect("old ring encrypts refresh receipt");

        let rotated_ring = TotpKeyRing::new(
            "key-v2",
            [
                TotpSecretKey::new("key-v1", [0x11; 32]),
                TotpSecretKey::new("key-v2", [0x22; 32]),
            ],
        )
        .expect("rotated key ring");
        let plaintext = rotated_ring
            .decrypt_with_context(&version, context, &ciphertext)
            .expect("previous key version decrypts unexpired receipt");
        assert_eq!(plaintext.as_slice(), b"encrypted refresh response");
    }

    #[test]
    fn key_ring_rejects_missing_duplicate_and_unknown_versions() {
        assert!(matches!(
            TotpKeyRing::new("missing", [TotpSecretKey::new("key-v1", [0x11; 32])]),
            Err(SecretError::MissingActiveKey)
        ));
        assert!(matches!(
            TotpKeyRing::new(
                "key-v1",
                [
                    TotpSecretKey::new("key-v1", [0x11; 32]),
                    TotpSecretKey::new("key-v1", [0x22; 32]),
                ],
            ),
            Err(SecretError::DuplicateKeyVersion)
        ));

        let ring = TotpKeyRing::new("key-v1", [TotpSecretKey::new("key-v1", [0x11; 32])])
            .expect("valid key ring");
        assert!(matches!(
            ring.decrypt("key-v0", Uuid::new_v4(), &[0; 64]),
            Err(SecretError::UnknownKeyVersion)
        ));
    }

    #[test]
    fn generates_random_160_bit_base32_secret() {
        let (first, encoded) = TotpSecretKey::generate_secret().expect("OS CSPRNG available");
        assert_eq!(first.len(), 20);
        assert_eq!(encoded.len(), 32);
        assert!(
            encoded
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || (b'2'..=b'7').contains(&byte))
        );
    }

    #[test]
    fn encrypts_and_decrypts_for_same_credential() {
        let key = test_key();
        let credential_id = Uuid::new_v4();
        let plaintext = b"private totp seed";
        let encrypted = key
            .encrypt(credential_id, plaintext)
            .expect("encryption succeeds");
        let decrypted = key
            .decrypt(credential_id, &encrypted)
            .expect("decryption succeeds");
        assert_eq!(decrypted.as_slice(), plaintext);
        assert_ne!(encrypted, plaintext);
    }

    #[test]
    fn ciphertext_cannot_be_moved_to_another_credential() {
        let key = test_key();
        let encrypted = key
            .encrypt(Uuid::new_v4(), b"private totp seed")
            .expect("encryption succeeds");
        assert!(matches!(
            key.decrypt(Uuid::new_v4(), &encrypted),
            Err(SecretError::Authentication)
        ));
    }

    #[test]
    fn detects_ciphertext_tampering_and_wrong_keys() {
        let credential_id = Uuid::new_v4();
        let encrypted = test_key()
            .encrypt(credential_id, b"private totp seed")
            .expect("encryption succeeds");
        let mut tampered = encrypted.clone();
        *tampered.last_mut().expect("ciphertext is non-empty") ^= 0x80;

        assert!(matches!(
            test_key().decrypt(credential_id, &tampered),
            Err(SecretError::Authentication)
        ));
        assert!(matches!(
            TotpSecretKey::new("test-v2", [0x24; 32]).decrypt(credential_id, &encrypted),
            Err(SecretError::Authentication)
        ));
    }

    #[test]
    fn context_bound_encryption_rejects_cross_protocol_reuse() {
        let key = test_key();
        let ciphertext = key
            .encrypt_with_context(b"amethys/test/refresh-receipt/v1", b"private receipt")
            .expect("context-bound encryption succeeds");
        let plaintext = key
            .decrypt_with_context(b"amethys/test/refresh-receipt/v1", &ciphertext)
            .expect("same context decrypts");
        assert_eq!(plaintext.as_slice(), b"private receipt");
        assert!(matches!(
            key.decrypt_with_context(b"amethys/test/totp/v1", &ciphertext),
            Err(SecretError::Authentication)
        ));
    }

    #[test]
    fn rejects_empty_plaintext_and_malformed_ciphertext() {
        let key = test_key();
        assert!(matches!(
            key.encrypt(Uuid::new_v4(), b""),
            Err(SecretError::InvalidCiphertext)
        ));
        assert!(matches!(
            key.decrypt(Uuid::new_v4(), &[1, 2, 3]),
            Err(SecretError::InvalidCiphertext)
        ));
    }
}
