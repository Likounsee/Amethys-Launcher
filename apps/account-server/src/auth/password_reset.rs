//! One-time, email-delivered password reset proofs.
//!
//! Only SHA-256 token digests are persisted. Consuming a proof, replacing the
//! password, revoking every existing session and recording the audit event are
//! committed in one PostgreSQL transaction.

use data_encoding::BASE64URL_NOPAD;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::mail_outbox::{NotificationKind, enqueue_notification_in_transaction};
use crate::{
    auth::password::{PasswordError, hash_password, verify_password},
    mail_outbox::{MailKind, MailOutboxError, enqueue_in_transaction},
    mfa::secret::TotpKeyRing,
};

const TOKEN_PREFIX: &str = "am_pw_";
const TOKEN_BYTES: usize = 32;
const TOKEN_LIFETIME_MINUTES: i32 = 30;

#[derive(Debug, Error)]
pub enum PasswordResetError {
    #[error("email address is invalid")]
    InvalidEmail,
    #[error("new password is invalid")]
    InvalidPassword,
    #[error("new password must differ from the current password")]
    PasswordReuse,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("password operation failed")]
    Password(#[from] PasswordError),
    #[error("operating-system random generator failed")]
    RandomFailure,
    #[error("durable email enqueue failed")]
    MailOutbox(#[from] MailOutboxError),
}

pub struct PasswordResetProof {
    pub token: Zeroizing<String>,
    pub expires_at_unix: i64,
}

/// Issue a reset proof only for an active, email-verified account. Callers
/// must return the same public response whether or not a proof was issued.
pub async fn request_password_reset(
    pool: &PgPool,
    email: &str,
) -> Result<Option<PasswordResetProof>, PasswordResetError> {
    request_password_reset_inner(pool, email, None).await
}

pub async fn request_password_reset_with_outbox(
    pool: &PgPool,
    email: &str,
    keyring: &TotpKeyRing,
) -> Result<Option<PasswordResetProof>, PasswordResetError> {
    request_password_reset_inner(pool, email, Some(keyring)).await
}

async fn request_password_reset_inner(
    pool: &PgPool,
    email: &str,
    mail_keyring: Option<&TotpKeyRing>,
) -> Result<Option<PasswordResetProof>, PasswordResetError> {
    let email = normalize_email(email)?;
    let mut random = Zeroizing::new([0_u8; TOKEN_BYTES]);
    getrandom::fill(&mut *random).map_err(|_| PasswordResetError::RandomFailure)?;
    let encoded = Zeroizing::new(BASE64URL_NOPAD.encode(&*random));
    let token = Zeroizing::new(format!("{TOKEN_PREFIX}{}", encoded.as_str()));
    let token_hash = Sha256::digest(token.as_bytes());

    let mut transaction = pool.begin().await?;
    let account_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE email_normalized = $1 AND status = 'active' \
         AND email_verified_at IS NOT NULL FOR UPDATE",
    )
    .bind(&email)
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(account_id) = account_id else {
        transaction.rollback().await?;
        return Ok(None);
    };

    // Bound opportunistic cleanup so expired/consumed proofs cannot grow the
    // table indefinitely without adding an unbounded write to reset requests.
    sqlx::query(
        "WITH stale AS ( \
             SELECT id FROM account_password_reset_tokens \
             WHERE created_at < NOW() - INTERVAL '1 day' \
             ORDER BY created_at LIMIT 1000 FOR UPDATE SKIP LOCKED \
         ) DELETE FROM account_password_reset_tokens AS token \
           USING stale WHERE token.id = stale.id",
    )
    .execute(&mut *transaction)
    .await?;

    sqlx::query(
        "UPDATE account_password_reset_tokens SET consumed_at = NOW() \
         WHERE account_id = $1 AND consumed_at IS NULL",
    )
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    let expires_at_unix = sqlx::query_scalar::<_, i64>(
        "INSERT INTO account_password_reset_tokens (id, account_id, token_hash, expires_at) \
         VALUES ($1, $2, $3, NOW() + make_interval(mins => $4)) \
         RETURNING FLOOR(EXTRACT(EPOCH FROM expires_at))::BIGINT",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(token_hash.as_slice())
    .bind(TOKEN_LIFETIME_MINUTES)
    .fetch_one(&mut *transaction)
    .await?;

    if let Some(keyring) = mail_keyring {
        enqueue_in_transaction(
            &mut transaction,
            keyring,
            account_id,
            MailKind::PasswordReset,
            &email,
            token.as_str(),
            expires_at_unix,
        )
        .await?;
    }

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type) \
         VALUES ($1, $2, 'account.password_reset.requested')",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;

    Ok(Some(PasswordResetProof {
        token,
        expires_at_unix,
    }))
}

/// Consume a reset proof exactly once and atomically replace the password.
/// Every active session is revoked so a lost/stolen session cannot survive a
/// password reset. MFA factors and recovery codes remain unchanged.
pub async fn reset_password(
    pool: &PgPool,
    token: &str,
    new_password: &str,
) -> Result<bool, PasswordResetError> {
    let Some(token_hash) = parse_and_hash_token(token) else {
        return Ok(false);
    };
    let new_hash = hash_password(new_password).map_err(|error| match error {
        PasswordError::InvalidPassword => PasswordResetError::InvalidPassword,
        other => PasswordResetError::Password(other),
    })?;

    let mut transaction = pool.begin().await?;
    // Discover the account without locking the proof first. All account
    // security flows lock account -> child rows, avoiding lock-order inversion
    // with concurrent reset requests that invalidate older proofs.
    let account_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT account_id FROM account_password_reset_tokens WHERE token_hash = $1",
    )
    .bind(token_hash.as_slice())
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(account_id) = account_id else {
        transaction.rollback().await?;
        return Ok(false);
    };

    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' \
         AND email_verified_at IS NOT NULL FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if active_account.is_none() {
        transaction.rollback().await?;
        return Ok(false);
    }

    let proof_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM account_password_reset_tokens \
         WHERE account_id = $1 AND token_hash = $2 \
           AND consumed_at IS NULL AND expires_at > NOW() FOR UPDATE",
    )
    .bind(account_id)
    .bind(token_hash.as_slice())
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(proof_id) = proof_id else {
        transaction.rollback().await?;
        return Ok(false);
    };

    let current_hash = sqlx::query_scalar::<_, String>(
        "SELECT password_hash FROM password_credentials WHERE account_id = $1 FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(PasswordResetError::Password(
        PasswordError::AccountUnavailable,
    ))?;
    if verify_password(new_password, &current_hash) {
        transaction.rollback().await?;
        return Err(PasswordResetError::PasswordReuse);
    }

    let consumed = sqlx::query(
        "UPDATE account_password_reset_tokens SET consumed_at = NOW() \
         WHERE id = $1 AND consumed_at IS NULL AND expires_at > NOW()",
    )
    .bind(proof_id)
    .execute(&mut *transaction)
    .await?;
    if consumed.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(false);
    }

    let changed = sqlx::query(
        "UPDATE password_credentials SET password_hash = $2, password_changed_at = NOW() \
         WHERE account_id = $1",
    )
    .bind(account_id)
    .bind(new_hash.as_str())
    .execute(&mut *transaction)
    .await?;
    if changed.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(false);
    }

    sqlx::query(
        "UPDATE account_sessions SET revoked_at = NOW() \
         WHERE account_id = $1 AND revoked_at IS NULL",
    )
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type) \
         VALUES ($1, $2, 'account.password_reset.completed')",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;
    enqueue_notification_in_transaction(
        &mut transaction,
        account_id,
        NotificationKind::ImportantNotice,
        None,
    )
    .await?;

    transaction.commit().await?;
    Ok(true)
}

fn normalize_email(email: &str) -> Result<String, PasswordResetError> {
    let normalized = email.trim().to_ascii_lowercase();
    if normalized.is_empty()
        || normalized.len() > 254
        || !normalized.is_ascii()
        || normalized.chars().any(char::is_control)
        || normalized.matches('@').count() != 1
        || normalized.starts_with('@')
        || normalized.ends_with('@')
        || !normalized
            .rsplit('@')
            .next()
            .is_some_and(|domain| domain.contains('.'))
    {
        return Err(PasswordResetError::InvalidEmail);
    }
    Ok(normalized)
}

fn parse_and_hash_token(token: &str) -> Option<[u8; 32]> {
    let encoded = token.strip_prefix(TOKEN_PREFIX)?;
    let decoded = BASE64URL_NOPAD.decode(encoded.as_bytes()).ok()?;
    let _: [u8; TOKEN_BYTES] = decoded.try_into().ok()?;
    // codeql[rust/weak-sensitive-data-hashing] The input is a uniformly random 256-bit bearer token, not a human password; fast SHA-256 is intentional.
    Some(Sha256::digest(token.as_bytes()).into())
}

#[cfg(test)]
mod tests {
    use super::{TOKEN_PREFIX, normalize_email, parse_and_hash_token};

    #[test]
    fn normalizes_email_and_rejects_malformed_addresses() {
        assert_eq!(
            normalize_email(" Player@Example.COM ").unwrap(),
            "player@example.com"
        );
        assert!(normalize_email("not-an-email").is_err());
        assert!(normalize_email("player@localhost").is_err());
    }

    #[test]
    fn reset_tokens_require_the_exact_prefix_and_random_payload_size() {
        assert!(parse_and_hash_token(&format!("{TOKEN_PREFIX}{}", "A".repeat(43))).is_some());
        assert!(parse_and_hash_token("am_pw_short").is_none());
        assert!(parse_and_hash_token(&format!("{TOKEN_PREFIX}{}=", "A".repeat(43))).is_none());
        assert!(
            parse_and_hash_token("am_ev_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghi").is_none()
        );
    }
}
