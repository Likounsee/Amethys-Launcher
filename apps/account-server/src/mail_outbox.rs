//! Durable encrypted outbox for one-time account email proofs.
//!
//! Delivery is at-least-once: a crash after SMTP accepts a message but before
//! the database acknowledgement can cause a duplicate. Proofs remain one-time.
use std::{sync::Arc, time::Duration};

use sqlx::{PgPool, Postgres, Row, Transaction};
use thiserror::Error;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    mailer::{AccountMailDelivery, MailerError},
    mfa::secret::TotpKeyRing,
};

const AAD_PREFIX: &str = "amethys/account/mail-outbox/v1/";
const MAX_ATTEMPTS: i16 = 12;
const LEASE_SECONDS: i64 = 90;
const BATCH_SIZE: i64 = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MailKind {
    Verification,
    PasswordReset,
    EmailChange,
}

impl MailKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Verification => "verification",
            Self::PasswordReset => "password_reset",
            Self::EmailChange => "email_change",
        }
    }

    fn parse(value: &str) -> Result<Self, MailOutboxError> {
        match value {
            "verification" => Ok(Self::Verification),
            "password_reset" => Ok(Self::PasswordReset),
            "email_change" => Ok(Self::EmailChange),
            _ => Err(MailOutboxError::InvalidMessageKind),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NotificationKind {
    NewDevice,
    SecurityAlert,
    ImportantNotice,
}

impl NotificationKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::NewDevice => "device",
            Self::SecurityAlert => "security",
            Self::ImportantNotice => "notice",
        }
    }

    fn parse(value: &str) -> Result<Self, MailOutboxError> {
        match value {
            "device" => Ok(Self::NewDevice),
            "security" => Ok(Self::SecurityAlert),
            "notice" => Ok(Self::ImportantNotice),
            _ => Err(MailOutboxError::InvalidMessageKind),
        }
    }
}

struct ClaimedNotification {
    id: Uuid,
    kind: NotificationKind,
    recipient: String,
    locale: String,
    attempts: i16,
}

pub(crate) async fn enqueue_notification_in_transaction(
    transaction: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    kind: NotificationKind,
    recipient_override: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO account_notification_outbox \
         (id, account_id, notification_kind, recipient_override) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(kind.as_str())
    .bind(recipient_override)
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

#[derive(Debug, Error)]
pub enum MailOutboxError {
    #[error("mail outbox database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("mail outbox encryption or decryption failed")]
    Encryption,
    #[error("mail outbox message kind is invalid")]
    InvalidMessageKind,
}

struct ClaimedMessage {
    id: Uuid,
    kind: MailKind,
    recipient: String,
    locale: String,
    key_version: String,
    ciphertext: Vec<u8>,
    attempts: i16,
}

pub async fn enqueue_in_transaction(
    transaction: &mut Transaction<'_, Postgres>,
    keyring: &TotpKeyRing,
    account_id: Uuid,
    kind: MailKind,
    recipient: &str,
    token: &str,
    proof_expires_at_unix: i64,
) -> Result<(), MailOutboxError> {
    let id = Uuid::new_v4();
    let context = format!("{AAD_PREFIX}{id}");
    let (key_version, ciphertext) = keyring
        .encrypt_with_context(context.as_bytes(), token.as_bytes())
        .map_err(|_| MailOutboxError::Encryption)?;
    sqlx::query(
        "INSERT INTO account_mail_outbox \
         (id, account_id, message_kind, recipient_normalized, encryption_key_version, encrypted_token, proof_expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, to_timestamp($7::double precision))",
    )
    .bind(id)
    .bind(account_id)
    .bind(kind.as_str())
    .bind(recipient)
    .bind(key_version)
    .bind(ciphertext)
    .bind(proof_expires_at_unix as f64)
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

/// Claims a bounded batch atomically. Expired leases are reclaimable after a
/// worker crash; SKIP LOCKED allows multiple service instances to cooperate.
async fn claim_batch(pool: &PgPool) -> Result<Vec<ClaimedMessage>, MailOutboxError> {
    let mut transaction = pool.begin().await?;
    sqlx::query(
        "WITH exhausted AS ( \
            SELECT id FROM account_mail_outbox \
            WHERE attempts >= $1 \
              AND (status = 'pending' OR (status = 'processing' AND lease_until < NOW())) \
            ORDER BY created_at LIMIT 1000 FOR UPDATE SKIP LOCKED \
         ) \
         UPDATE account_mail_outbox AS outbox \
         SET status = 'dead', lease_until = NULL, \
             last_error_code = 'attempts_exhausted', encrypted_token = NULL \
         FROM exhausted WHERE outbox.id = exhausted.id",
    )
    .bind(MAX_ATTEMPTS)
    .execute(&mut *transaction)
    .await?;
    sqlx::query(
        "WITH expired AS ( \
            SELECT id FROM account_mail_outbox \
            WHERE proof_expires_at <= NOW() \
              AND (status = 'pending' OR (status = 'processing' AND lease_until < NOW())) \
            ORDER BY proof_expires_at LIMIT 1000 FOR UPDATE SKIP LOCKED \
         ) \
         UPDATE account_mail_outbox AS outbox \
         SET status = 'dead', lease_until = NULL, \
             encrypted_token = NULL, last_error_code = 'proof_expired' \
         FROM expired WHERE outbox.id = expired.id",
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query(
        "DELETE FROM account_mail_outbox WHERE id IN (\
            SELECT id FROM account_mail_outbox \
            WHERE status IN ('delivered', 'dead') AND created_at < NOW() - INTERVAL '30 days' \
            ORDER BY created_at LIMIT 1000 FOR UPDATE SKIP LOCKED\
        )",
    )
    .execute(&mut *transaction)
    .await?;
    let rows = sqlx::query(
        "WITH candidates AS ( \
            SELECT id FROM account_mail_outbox \
            WHERE attempts < $1 AND available_at <= NOW() AND proof_expires_at > NOW() \
              AND (status = 'pending' OR (status = 'processing' AND lease_until < NOW())) \
            ORDER BY available_at, created_at \
            LIMIT $2 FOR UPDATE SKIP LOCKED \
         ) \
         UPDATE account_mail_outbox AS outbox \
         SET status = 'processing', attempts = attempts + 1, \
             lease_until = NOW() + make_interval(secs => $3), last_error_code = NULL \
         FROM candidates WHERE outbox.id = candidates.id \
         RETURNING outbox.id, outbox.message_kind, outbox.recipient_normalized, \
                   (SELECT preferred_locale FROM account_profiles WHERE account_id = outbox.account_id) AS preferred_locale, outbox.encryption_key_version, outbox.encrypted_token, outbox.attempts",
    )
    .bind(MAX_ATTEMPTS)
    .bind(BATCH_SIZE)
    .bind(LEASE_SECONDS as f64)
    .fetch_all(&mut *transaction)
    .await?;
    transaction.commit().await?;

    rows.into_iter()
        .map(|row| {
            Ok(ClaimedMessage {
                id: row.try_get("id")?,
                kind: MailKind::parse(&row.try_get::<String, _>("message_kind")?)?,
                recipient: row.try_get("recipient_normalized")?,
                locale: row.try_get("preferred_locale")?,
                key_version: row.try_get("encryption_key_version")?,
                ciphertext: row.try_get("encrypted_token")?,
                attempts: row.try_get("attempts")?,
            })
        })
        .collect()
}

async fn acknowledge(pool: &PgPool, id: Uuid) -> Result<(), MailOutboxError> {
    sqlx::query(
        "UPDATE account_mail_outbox SET status = 'delivered', delivered_at = NOW(), \
         lease_until = NULL, encrypted_token = NULL, last_error_code = NULL \
         WHERE id = $1 AND status = 'processing'",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

async fn retry_or_dead_letter(
    pool: &PgPool,
    message: &ClaimedMessage,
) -> Result<(), MailOutboxError> {
    let terminal = message.attempts >= MAX_ATTEMPTS;
    // Exponential backoff, capped at six hours; jitter is unnecessary for
    // correctness because SKIP LOCKED and bounded batches already spread load.
    let delay_seconds = 30_i64
        .saturating_mul(1_i64 << message.attempts.saturating_sub(1).min(10) as u32)
        .min(21_600);
    sqlx::query(
        "UPDATE account_mail_outbox SET status = $2, lease_until = NULL, \
         encrypted_token = CASE WHEN $2 = 'dead' THEN NULL ELSE encrypted_token END, \
         available_at = CASE WHEN $2 = 'pending' \
             THEN NOW() + make_interval(secs => $3) ELSE available_at END, \
         last_error_code = 'delivery_failed' \
         WHERE id = $1 AND status = 'processing'",
    )
    .bind(message.id)
    .bind(if terminal { "dead" } else { "pending" })
    .bind(delay_seconds as f64)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn deliver_pending_batch(
    pool: &PgPool,
    keyring: &TotpKeyRing,
    mailer: &dyn AccountMailDelivery,
) -> Result<usize, MailOutboxError> {
    let messages = claim_batch(pool).await?;
    let count = messages.len();
    for message in messages {
        let context = format!("{AAD_PREFIX}{}", message.id);
        let mut plaintext = match keyring.decrypt_with_context(
            &message.key_version,
            context.as_bytes(),
            &message.ciphertext,
        ) {
            Ok(plaintext) => plaintext,
            Err(_) => {
                sqlx::query(
                    "UPDATE account_mail_outbox SET status = 'dead', lease_until = NULL, \
                     encrypted_token = NULL, last_error_code = 'decryption_failed' \
                     WHERE id = $1 AND status = 'processing'",
                )
                .bind(message.id)
                .execute(pool)
                .await?;
                continue;
            }
        };
        let token = match String::from_utf8(std::mem::take(&mut *plaintext)) {
            Ok(token) => Zeroizing::new(token),
            Err(error) => {
                let mut invalid_bytes = error.into_bytes();
                invalid_bytes.zeroize();
                sqlx::query(
                    "UPDATE account_mail_outbox SET status = 'dead', lease_until = NULL, \
                     encrypted_token = NULL, last_error_code = 'invalid_payload' \
                     WHERE id = $1 AND status = 'processing'",
                )
                .bind(message.id)
                .execute(pool)
                .await?;
                continue;
            }
        };
        let delivery = match message.kind {
            MailKind::Verification => {
                mailer
                    .send_verification(&message.recipient, &message.locale, &token)
                    .await
            }
            MailKind::PasswordReset => {
                mailer
                    .send_password_reset(&message.recipient, &message.locale, &token)
                    .await
            }
            MailKind::EmailChange => {
                mailer
                    .send_email_change(&message.recipient, &message.locale, &token)
                    .await
            }
        };
        match delivery {
            Ok(()) => acknowledge(pool, message.id).await?,
            Err(MailerError::InvalidMessage | MailerError::InvalidConfiguration) => {
                // Permanent data/configuration failures should not retry forever.
                sqlx::query(
                    "UPDATE account_mail_outbox SET status = 'dead', lease_until = NULL, \
                     encrypted_token = NULL, last_error_code = 'permanent_delivery_failure' \
                     WHERE id = $1 AND status = 'processing'",
                )
                .bind(message.id)
                .execute(pool)
                .await?;
            }
            Err(MailerError::Delivery) => retry_or_dead_letter(pool, &message).await?,
        }
    }
    Ok(count)
}

/// Start the long-running worker. Multiple instances are safe to run in
/// parallel; claims are serialized only for each bounded batch.
async fn claim_notification_batch(
    pool: &PgPool,
) -> Result<Vec<ClaimedNotification>, MailOutboxError> {
    let mut transaction = pool.begin().await?;
    sqlx::query(
        "WITH exhausted AS ( \
            SELECT id FROM account_notification_outbox \
            WHERE attempts >= $1 \
              AND (status = 'pending' OR (status = 'processing' AND lease_until < NOW())) \
            ORDER BY created_at LIMIT 1000 FOR UPDATE SKIP LOCKED \
         ) \
         UPDATE account_notification_outbox AS outbox \
         SET status = 'dead', lease_until = NULL, last_error_code = 'attempts_exhausted' \
         FROM exhausted WHERE outbox.id = exhausted.id",
    )
    .bind(MAX_ATTEMPTS)
    .execute(&mut *transaction)
    .await?;
    sqlx::query(
        "DELETE FROM account_notification_outbox WHERE id IN (\
            SELECT id FROM account_notification_outbox \
            WHERE status IN ('delivered', 'dead') AND created_at < NOW() - INTERVAL '30 days' \
            ORDER BY created_at LIMIT 1000 FOR UPDATE SKIP LOCKED\
        )",
    )
    .execute(&mut *transaction)
    .await?;
    let rows = sqlx::query(
        "WITH candidates AS ( \
            SELECT outbox.id FROM account_notification_outbox AS outbox \
            INNER JOIN accounts ON accounts.id = outbox.account_id \
            WHERE outbox.attempts < $1 AND outbox.available_at <= NOW() \
              AND (outbox.status = 'pending' OR (outbox.status = 'processing' AND outbox.lease_until < NOW())) \
              AND accounts.status = 'active' \
              AND (outbox.recipient_override IS NOT NULL OR accounts.email_verified_at IS NOT NULL) \
            ORDER BY outbox.available_at, outbox.created_at \
            LIMIT $2 FOR UPDATE OF outbox SKIP LOCKED \
         ) \
         UPDATE account_notification_outbox AS outbox \
         SET status = 'processing', attempts = attempts + 1, \
             lease_until = NOW() + make_interval(secs => $3), last_error_code = NULL \
         FROM candidates WHERE outbox.id = candidates.id \
         RETURNING outbox.id, outbox.notification_kind, outbox.attempts, \
                   COALESCE(outbox.recipient_override, \
                       (SELECT email_normalized FROM accounts WHERE id = outbox.account_id)) AS recipient, \
                   COALESCE((SELECT preferred_locale FROM account_profiles WHERE account_id = outbox.account_id), 'fr-FR') AS preferred_locale",
    )
    .bind(MAX_ATTEMPTS)
    .bind(BATCH_SIZE)
    .bind(LEASE_SECONDS as f64)
    .fetch_all(&mut *transaction)
    .await?;
    transaction.commit().await?;
    rows.into_iter()
        .map(|row| {
            Ok(ClaimedNotification {
                id: row.try_get("id")?,
                kind: NotificationKind::parse(&row.try_get::<String, _>("notification_kind")?)?,
                recipient: row.try_get("recipient")?,
                locale: row.try_get("preferred_locale")?,
                attempts: row.try_get("attempts")?,
            })
        })
        .collect()
}

pub async fn deliver_notification_batch(
    pool: &PgPool,
    mailer: &dyn AccountMailDelivery,
) -> Result<usize, MailOutboxError> {
    let notifications = claim_notification_batch(pool).await?;
    let count = notifications.len();
    for notification in notifications {
        match mailer
            .send_notification(
                &notification.recipient,
                &notification.locale,
                notification.kind.as_str(),
            )
            .await
        {
            Ok(()) => {
                sqlx::query(
                    "UPDATE account_notification_outbox SET status = 'delivered', \
                     delivered_at = NOW(), lease_until = NULL, last_error_code = NULL \
                     WHERE id = $1 AND status = 'processing'",
                )
                .bind(notification.id)
                .execute(pool)
                .await?;
            }
            Err(MailerError::InvalidMessage | MailerError::InvalidConfiguration) => {
                sqlx::query(
                    "UPDATE account_notification_outbox SET status = 'dead', \
                     lease_until = NULL, last_error_code = 'permanent_delivery_failure' \
                     WHERE id = $1 AND status = 'processing'",
                )
                .bind(notification.id)
                .execute(pool)
                .await?;
            }
            Err(MailerError::Delivery) => {
                let terminal = notification.attempts >= MAX_ATTEMPTS;
                let delay_seconds = 30_i64
                    .saturating_mul(1_i64 << notification.attempts.saturating_sub(1).min(10) as u32)
                    .min(21_600);
                sqlx::query(
                    "UPDATE account_notification_outbox SET status = $2, lease_until = NULL, \
                     available_at = CASE WHEN $2 = 'pending' \
                         THEN NOW() + make_interval(secs => $3) ELSE available_at END, \
                     last_error_code = 'delivery_failed' \
                     WHERE id = $1 AND status = 'processing'",
                )
                .bind(notification.id)
                .bind(if terminal { "dead" } else { "pending" })
                .bind(delay_seconds as f64)
                .execute(pool)
                .await?;
            }
        }
    }
    Ok(count)
}

pub async fn run_worker(
    pool: PgPool,
    keyring: Arc<TotpKeyRing>,
    mailer: Arc<dyn AccountMailDelivery>,
) {
    let mut interval = tokio::time::interval(Duration::from_secs(2));
    loop {
        interval.tick().await;
        let proof_result = deliver_pending_batch(&pool, &keyring, mailer.as_ref()).await;
        let notification_result = deliver_notification_batch(&pool, mailer.as_ref()).await;
        match (proof_result, notification_result) {
            (Ok(proofs), Ok(notifications)) if proofs + notifications > 0 => {
                tracing::info!(
                    proof_messages = proofs,
                    notification_messages = notifications,
                    "account email outbox batch processed"
                )
            }
            (Ok(_), Ok(_)) => {}
            _ => tracing::warn!("account email outbox worker batch failed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AAD_PREFIX, MailKind};
    use crate::mfa::secret::{TotpKeyRing, TotpSecretKey};
    use uuid::Uuid;

    #[test]
    fn encrypted_mail_proofs_are_bound_to_the_outbox_row_and_key_version() {
        let old_ring = TotpKeyRing::new("mail-v1", [TotpSecretKey::new("mail-v1", [0x11; 32])])
            .expect("construct initial mail key ring");
        let row_id = Uuid::new_v4();
        let context = format!("{AAD_PREFIX}{row_id}");
        let token = "am_pw_a-long-one-time-secret";
        let (version, ciphertext) = old_ring
            .encrypt_with_context(context.as_bytes(), token.as_bytes())
            .expect("encrypt mail proof");
        assert_eq!(version, "mail-v1");
        assert_ne!(ciphertext.as_slice(), token.as_bytes());

        let rotated_ring = TotpKeyRing::new(
            "mail-v2",
            [
                TotpSecretKey::new("mail-v1", [0x11; 32]),
                TotpSecretKey::new("mail-v2", [0x22; 32]),
            ],
        )
        .expect("construct overlapping mail key ring");
        let plaintext = rotated_ring
            .decrypt_with_context(&version, context.as_bytes(), &ciphertext)
            .expect("old outbox ciphertext remains decryptable during rotation");
        assert_eq!(plaintext.as_slice(), token.as_bytes());

        let wrong_context = format!("{AAD_PREFIX}{}", Uuid::new_v4());
        assert!(
            rotated_ring
                .decrypt_with_context(&version, wrong_context.as_bytes(), &ciphertext)
                .is_err(),
            "a ciphertext must not be transferable to another outbox row"
        );
        assert!(
            rotated_ring
                .decrypt_with_context(&version, b"amethys/account/totp/v1", &ciphertext,)
                .is_err(),
            "mail payloads must not be reusable across encryption domains"
        );
    }

    #[test]
    fn notification_kind_parser_accepts_only_supported_categories() {
        assert_eq!(
            super::NotificationKind::parse("device").unwrap(),
            super::NotificationKind::NewDevice
        );
        assert_eq!(
            super::NotificationKind::parse("security").unwrap(),
            super::NotificationKind::SecurityAlert
        );
        assert_eq!(
            super::NotificationKind::parse("notice").unwrap(),
            super::NotificationKind::ImportantNotice
        );
        assert!(super::NotificationKind::parse("arbitrary").is_err());
    }

    #[test]
    fn mail_kind_parser_rejects_unknown_database_values() {
        assert_eq!(
            MailKind::parse("verification").unwrap(),
            MailKind::Verification
        );
        assert_eq!(
            MailKind::parse("password_reset").unwrap(),
            MailKind::PasswordReset
        );
        assert_eq!(
            MailKind::parse("email_change").unwrap(),
            MailKind::EmailChange
        );
        assert!(MailKind::parse("arbitrary").is_err());
    }
}
