//! Bounded online re-encryption for versioned account-data keys.
//!
//! Rotation is deliberately data-plane only: the deployment provisions the
//! active and retiring keys before changing the active version. Every batch
//! uses row locks with SKIP LOCKED so replicas can cooperate without blocking
//! authentication or mail delivery. Unknown old key versions fail closed.
use std::{sync::Arc, time::Duration};

use sqlx::{PgPool, Row};
use thiserror::Error;
use tokio::time::interval;
use tracing::{info, warn};

use crate::mfa::secret::TotpKeyRing;

const ROTATION_BATCH_SIZE: i64 = 100;
const ROTATION_INTERVAL: Duration = Duration::from_secs(60);
const MAIL_AAD_PREFIX: &str = "amethys/account/mail-outbox/v1/";

#[derive(Debug, Error)]
pub enum KeyRotationError {
    #[error("key rotation database operation failed")]
    Database(#[from] sqlx::Error),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RotationReport {
    pub rotated: usize,
    pub failed: usize,
}

/// Re-encrypt active TOTP credentials with the ring's active key.
pub async fn rotate_totp_batch(
    pool: &PgPool,
    keyring: &TotpKeyRing,
) -> Result<RotationReport, KeyRotationError> {
    let mut transaction = pool.begin().await?;
    let rows = sqlx::query(
        "SELECT mfa_credential_id, encryption_key_version, encrypted_secret \
         FROM totp_credentials WHERE encryption_key_version <> $1 \
         ORDER BY mfa_credential_id LIMIT $2 FOR UPDATE SKIP LOCKED",
    )
    .bind(keyring.active_version())
    .bind(ROTATION_BATCH_SIZE)
    .fetch_all(&mut *transaction)
    .await?;

    let mut report = RotationReport::default();
    for row in rows {
        let credential_id: uuid::Uuid = row.try_get("mfa_credential_id")?;
        let old_version: String = row.try_get("encryption_key_version")?;
        let ciphertext: Vec<u8> = row.try_get("encrypted_secret")?;
        let plaintext = match keyring.decrypt(&old_version, credential_id, &ciphertext) {
            Ok(plaintext) => plaintext,
            Err(_) => {
                report.failed += 1;
                continue;
            }
        };
        let (new_version, replacement) =
            match keyring.encrypt(credential_id, plaintext.as_slice()) {
                Ok(encrypted) => encrypted,
                Err(_) => {
                    report.failed += 1;
                    continue;
                }
            };
        let result = sqlx::query(
            "UPDATE totp_credentials SET encryption_key_version = $2, encrypted_secret = $3 \
             WHERE mfa_credential_id = $1 AND encryption_key_version = $4",
        )
        .bind(credential_id)
        .bind(new_version)
        .bind(replacement)
        .bind(old_version)
        .execute(&mut *transaction)
        .await?;
        report.rotated += result.rows_affected() as usize;
    }
    transaction.commit().await?;
    Ok(report)
}

/// Re-encrypt queued email proofs. Delivered/dead rows have no ciphertext.
pub async fn rotate_mail_batch(
    pool: &PgPool,
    keyring: &TotpKeyRing,
) -> Result<RotationReport, KeyRotationError> {
    let mut transaction = pool.begin().await?;
    let rows = sqlx::query(
        "SELECT id, encryption_key_version, encrypted_token \
         FROM account_mail_outbox \
         WHERE encrypted_token IS NOT NULL AND proof_expires_at > NOW() \
           AND encryption_key_version <> $1 \
         ORDER BY created_at, id LIMIT $2 FOR UPDATE SKIP LOCKED",
    )
    .bind(keyring.active_version())
    .bind(ROTATION_BATCH_SIZE)
    .fetch_all(&mut *transaction)
    .await?;

    let mut report = RotationReport::default();
    for row in rows {
        let id: uuid::Uuid = row.try_get("id")?;
        let old_version: String = row.try_get("encryption_key_version")?;
        let ciphertext: Vec<u8> = row.try_get("encrypted_token")?;
        let context = format!("{MAIL_AAD_PREFIX}{id}");
        let plaintext =
            match keyring.decrypt_with_context(&old_version, context.as_bytes(), &ciphertext) {
                Ok(plaintext) => plaintext,
                Err(_) => {
                    report.failed += 1;
                    continue;
                }
            };
        let (new_version, replacement) =
            match keyring.encrypt_with_context(context.as_bytes(), plaintext.as_slice()) {
                Ok(encrypted) => encrypted,
                Err(_) => {
                    report.failed += 1;
                    continue;
                }
            };
        let result = sqlx::query(
            "UPDATE account_mail_outbox SET encryption_key_version = $2, encrypted_token = $3 \
             WHERE id = $1 AND encryption_key_version = $4 AND encrypted_token IS NOT NULL",
        )
        .bind(id)
        .bind(new_version)
        .bind(replacement)
        .bind(old_version)
        .execute(&mut *transaction)
        .await?;
        report.rotated += result.rows_affected() as usize;
    }
    transaction.commit().await?;
    Ok(report)
}

/// Keep retiring keys until these bounded workers have migrated all durable
/// ciphertext. Refresh receipts intentionally expire naturally within 24h.
pub async fn run_worker(
    pool: PgPool,
    totp_keyring: Option<Arc<TotpKeyRing>>,
    mail_keyring: Option<Arc<TotpKeyRing>>,
) {
    let mut ticker = interval(ROTATION_INTERVAL);
    loop {
        ticker.tick().await;
        if let Some(keyring) = totp_keyring.as_deref() {
            match rotate_totp_batch(&pool, keyring).await {
                Ok(report) => {
                    if report.rotated > 0 {
                        info!(rotated = report.rotated, "TOTP encryption keys rotated");
                    }
                    if report.failed > 0 {
                        warn!(
                            failed = report.failed,
                            "TOTP encryption-key rows could not be rotated"
                        );
                    }
                }
                Err(_) => warn!("TOTP encryption-key rotation batch failed"),
            }
        }
        if let Some(keyring) = mail_keyring.as_deref() {
            match rotate_mail_batch(&pool, keyring).await {
                Ok(report) => {
                    if report.rotated > 0 {
                        info!(
                            rotated = report.rotated,
                            "account mail encryption keys rotated"
                        );
                    }
                    if report.failed > 0 {
                        warn!(
                            failed = report.failed,
                            "account mail encryption-key rows could not be rotated"
                        );
                    }
                }
                Err(_) => warn!("account mail encryption-key rotation batch failed"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::mfa::secret::{TotpKeyRing, TotpSecretKey};

    #[test]
    fn new_active_key_can_read_retiring_data_and_reencrypt_it() {
        let old =
            TotpKeyRing::new("old", [TotpSecretKey::new("old", [0x11; 32])]).expect("old key ring");
        let credential_id = uuid::Uuid::new_v4();
        let (old_version, ciphertext) = old
            .encrypt(credential_id, b"totp-secret")
            .expect("encrypt with old key");

        let rotated = TotpKeyRing::new(
            "new",
            [
                TotpSecretKey::new("old", [0x11; 32]),
                TotpSecretKey::new("new", [0x22; 32]),
            ],
        )
        .expect("overlapping key ring");
        let plaintext = rotated
            .decrypt(&old_version, credential_id, &ciphertext)
            .expect("decrypt with retiring key");
        let (new_version, new_ciphertext) = rotated
            .encrypt(credential_id, plaintext.as_slice())
            .expect("encrypt with active key");
        assert_eq!(new_version, "new");
        assert_eq!(
            rotated
                .decrypt(&new_version, credential_id, &new_ciphertext)
                .expect("decrypt with active key")
                .as_slice(),
            b"totp-secret"
        );
    }
}
