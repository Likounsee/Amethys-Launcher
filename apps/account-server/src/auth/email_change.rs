//! One-time, recently-MFA-authorized account email changes.
use data_encoding::BASE64URL_NOPAD;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::mail_outbox::{NotificationKind, enqueue_notification_in_transaction};
use crate::{
    mail_outbox::{MailKind, MailOutboxError, enqueue_in_transaction},
    mfa::{has_recent_mfa_reauthentication, secret::TotpKeyRing},
};

const TOKEN_PREFIX: &str = "am_ec_";
const TOKEN_BYTES: usize = 32;
const TOKEN_LIFETIME_MINUTES: i32 = 30;

#[derive(Debug, Error)]
pub enum EmailChangeError {
    #[error("email address is invalid")]
    InvalidEmail,
    #[error("display name is invalid")]
    InvalidDisplayName,
    #[error("recent MFA authentication is required")]
    RecentMfaAuthenticationRequired,
    #[error("authenticated session is unavailable")]
    SessionUnavailable,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("operating-system random generator failed")]
    RandomFailure,
    #[error("durable email enqueue failed")]
    MailOutbox(#[from] MailOutboxError),
}

pub struct EmailChangeProof {
    pub token: Zeroizing<String>,
    pub expires_at_unix: i64,
}

/// Create or replace a pending change. The caller must enforce recent MFA
/// using the authenticated session's server-issued timestamp.
pub async fn begin_email_change(
    pool: &PgPool,
    account_id: Uuid,
    current_session_id: Uuid,
    new_email: &str,
) -> Result<Option<EmailChangeProof>, EmailChangeError> {
    begin_email_change_inner(pool, account_id, current_session_id, new_email, None).await
}

pub async fn begin_email_change_with_outbox(
    pool: &PgPool,
    account_id: Uuid,
    current_session_id: Uuid,
    new_email: &str,
    keyring: &TotpKeyRing,
) -> Result<Option<EmailChangeProof>, EmailChangeError> {
    begin_email_change_inner(
        pool,
        account_id,
        current_session_id,
        new_email,
        Some(keyring),
    )
    .await
}

async fn begin_email_change_inner(
    pool: &PgPool,
    account_id: Uuid,
    current_session_id: Uuid,
    new_email: &str,
    mail_keyring: Option<&TotpKeyRing>,
) -> Result<Option<EmailChangeProof>, EmailChangeError> {
    let email = normalize_email(new_email)?;
    let mut random = Zeroizing::new([0_u8; TOKEN_BYTES]);
    getrandom::fill(&mut *random).map_err(|_| EmailChangeError::RandomFailure)?;
    let token = Zeroizing::new(format!(
        "{TOKEN_PREFIX}{}",
        BASE64URL_NOPAD.encode(&*random)
    ));
    let token_hash = Sha256::digest(token.as_bytes());

    // Run bounded cleanup before taking the account row lock to keep lock order
    // consistent with confirmation transactions.
    sqlx::query(
        "DELETE FROM account_email_change_tokens WHERE id IN (\
            SELECT id FROM account_email_change_tokens \
            WHERE created_at < NOW() - INTERVAL '7 days' \
            ORDER BY created_at LIMIT 1000\
        )",
    )
    .execute(pool)
    .await?;

    let mut tx = pool.begin().await?;
    let account_exists = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' AND email_verified_at IS NOT NULL FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    if account_exists.is_none() {
        tx.rollback().await?;
        return Ok(None);
    }
    let session_mfa_time = sqlx::query_scalar::<_, i64>(
        "SELECT FLOOR(EXTRACT(EPOCH FROM mfa_authenticated_at))::BIGINT \
         FROM account_sessions WHERE id = $1 AND account_id = $2 \
           AND revoked_at IS NULL AND access_expires_at > NOW() \
           AND refresh_expires_at > NOW() FOR UPDATE",
    )
    .bind(current_session_id)
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(EmailChangeError::SessionUnavailable)?;
    if !has_recent_mfa_reauthentication(session_mfa_time) {
        return Err(EmailChangeError::RecentMfaAuthenticationRequired);
    }

    // Serialize competing attempts to claim the same normalized address.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(&email)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE account_email_change_tokens SET consumed_at = NOW() \
         WHERE pending_email_normalized = $1 AND consumed_at IS NULL AND expires_at <= NOW()",
    )
    .bind(&email)
    .execute(&mut *tx)
    .await?;

    let unavailable = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM accounts WHERE email_normalized = $1) \
         OR EXISTS(SELECT 1 FROM account_email_change_tokens WHERE pending_email_normalized = $1 AND account_id <> $2 AND consumed_at IS NULL AND expires_at > NOW())",
    )
    .bind(&email)
    .bind(account_id)
    .fetch_one(&mut *tx)
    .await?;
    if unavailable {
        tx.rollback().await?;
        return Ok(None);
    }

    sqlx::query(
        "UPDATE account_email_change_tokens SET consumed_at = NOW() \
         WHERE account_id = $1 AND consumed_at IS NULL",
    )
    .bind(account_id)
    .execute(&mut *tx)
    .await?;

    let expires_at_unix = sqlx::query_scalar::<_, i64>(
        "INSERT INTO account_email_change_tokens \
         (id, account_id, pending_email_normalized, token_hash, expires_at) \
         VALUES ($1, $2, $3, $4, NOW() + make_interval(mins => $5)) \
         RETURNING FLOOR(EXTRACT(EPOCH FROM expires_at))::BIGINT",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(&email)
    .bind(token_hash.as_slice())
    .bind(TOKEN_LIFETIME_MINUTES)
    .fetch_one(&mut *tx)
    .await?;

    if let Some(keyring) = mail_keyring {
        enqueue_in_transaction(
            &mut tx,
            keyring,
            account_id,
            MailKind::EmailChange,
            &email,
            token.as_str(),
            expires_at_unix,
        )
        .await?;
    }

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'account.email.change_requested', jsonb_build_object('new_email_domain', split_part($3, '@', 2)))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(&email)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Some(EmailChangeProof {
        token,
        expires_at_unix,
    }))
}

/// Consume the proof once, update the unique address and revoke every other
/// session atomically. The current authenticated session is retained.
pub async fn confirm_email_change(
    pool: &PgPool,
    account_id: Uuid,
    current_session_id: Uuid,
    token: &str,
) -> Result<bool, EmailChangeError> {
    let Some(token_hash) = parse_token_hash(token) else {
        return Ok(false);
    };
    let mut tx = pool.begin().await?;
    let old_email = sqlx::query_scalar::<_, String>(
        "SELECT email_normalized FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(old_email) = old_email else {
        tx.rollback().await?;
        return Ok(false);
    };
    let session_mfa_time = sqlx::query_scalar::<_, i64>(
        "SELECT FLOOR(EXTRACT(EPOCH FROM mfa_authenticated_at))::BIGINT \
         FROM account_sessions WHERE id = $1 AND account_id = $2 \
           AND revoked_at IS NULL AND access_expires_at > NOW() \
           AND refresh_expires_at > NOW() FOR UPDATE",
    )
    .bind(current_session_id)
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(EmailChangeError::SessionUnavailable)?;
    if !has_recent_mfa_reauthentication(session_mfa_time) {
        return Err(EmailChangeError::RecentMfaAuthenticationRequired);
    }

    // Read the immutable target address first, then lock it. Account-row locks
    // are always acquired before address advisory locks across both flows.
    let row = sqlx::query(
        "SELECT id, pending_email_normalized FROM account_email_change_tokens \
         WHERE account_id = $1 AND token_hash = $2 AND consumed_at IS NULL \
           AND expires_at > NOW()",
    )
    .bind(account_id)
    .bind(token_hash.as_slice())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        tx.rollback().await?;
        return Ok(false);
    };
    let token_id: Uuid = row.try_get("id")?;
    let email: String = row.try_get("pending_email_normalized")?;

    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(&email)
        .execute(&mut *tx)
        .await?;

    let locked_token = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM account_email_change_tokens \
         WHERE id = $1 AND account_id = $2 AND consumed_at IS NULL AND expires_at > NOW() FOR UPDATE",
    )
    .bind(token_id)
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    if locked_token.is_none() {
        tx.rollback().await?;
        return Ok(false);
    }

    let updated = match sqlx::query(
        "UPDATE accounts SET email_normalized = $1, email_verified_at = NOW(), updated_at = NOW() \
         WHERE id = $2 AND status = 'active' AND NOT EXISTS (\
             SELECT 1 FROM accounts WHERE email_normalized = $1 AND id <> $2\
         )",
    )
    .bind(&email)
    .bind(account_id)
    .execute(&mut *tx)
    .await
    {
        Ok(result) => result,
        Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("23505") => {
            tx.rollback().await?;
            return Ok(false);
        }
        Err(error) => return Err(EmailChangeError::Database(error)),
    };
    if updated.rows_affected() != 1 {
        tx.rollback().await?;
        return Ok(false);
    }

    let consumed = sqlx::query(
        "UPDATE account_email_change_tokens SET consumed_at = NOW() \
         WHERE id = $1 AND consumed_at IS NULL AND expires_at > NOW()",
    )
    .bind(token_id)
    .execute(&mut *tx)
    .await?;
    if consumed.rows_affected() != 1 {
        tx.rollback().await?;
        return Ok(false);
    }

    sqlx::query(
        "UPDATE account_email_change_tokens SET consumed_at = NOW() \
         WHERE account_id = $1 AND consumed_at IS NULL",
    )
    .bind(account_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE account_password_reset_tokens SET consumed_at = NOW() \
         WHERE account_id = $1 AND consumed_at IS NULL",
    )
    .bind(account_id)
    .execute(&mut *tx)
    .await?;
    let revoked_sessions = sqlx::query(
        "UPDATE account_sessions SET revoked_at = NOW() \
         WHERE account_id = $1 AND id <> $2 AND revoked_at IS NULL",
    )
    .bind(account_id)
    .bind(current_session_id)
    .execute(&mut *tx)
    .await?;
    if revoked_sessions.rows_affected() > 0 {
        sqlx::query(
            "INSERT INTO account_session_security_events (id, account_id, session_id, event_type) \
             VALUES ($1, $2, $3, 'session.revoked_others')",
        )
        .bind(Uuid::new_v4())
        .bind(account_id)
        .bind(current_session_id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'account.email.changed', jsonb_build_object('new_email_domain', split_part($3, '@', 2)))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(&email)
    .execute(&mut *tx)
    .await?;
    // Notify both the new address and the address that was just replaced.
    enqueue_notification_in_transaction(
        &mut tx,
        account_id,
        NotificationKind::ImportantNotice,
        None,
    )
    .await?;
    enqueue_notification_in_transaction(
        &mut tx,
        account_id,
        NotificationKind::ImportantNotice,
        Some(&old_email),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

pub fn validate_display_name(display_name: &str) -> Result<&str, EmailChangeError> {
    let name = display_name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(EmailChangeError::InvalidDisplayName);
    }
    Ok(name)
}

pub async fn update_display_name(
    pool: &PgPool,
    account_id: Uuid,
    display_name: &str,
) -> Result<(), EmailChangeError> {
    let name = validate_display_name(display_name)?;
    let mut tx = pool.begin().await?;
    let result = sqlx::query(
        "UPDATE accounts SET display_name = $1, updated_at = NOW() WHERE id = $2 AND status = 'active'",
    )
    .bind(name)
    .bind(account_id)
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() != 1 {
        tx.rollback().await?;
        return Err(EmailChangeError::Database(sqlx::Error::RowNotFound));
    }
    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type) \
         VALUES ($1, $2, 'account.profile.updated')",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn get_profile(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<(String, Option<String>, i64), EmailChangeError> {
    let row = sqlx::query(
        "SELECT email_normalized, display_name, FLOOR(EXTRACT(EPOCH FROM created_at))::BIGINT AS created_at_unix \
         FROM accounts WHERE id = $1 AND status = 'active'",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await?;
    Ok((
        row.try_get("email_normalized")?,
        row.try_get("display_name")?,
        row.try_get("created_at_unix")?,
    ))
}

fn normalize_email(email: &str) -> Result<String, EmailChangeError> {
    let normalized = email.trim().to_ascii_lowercase();
    if normalized.is_empty()
        || normalized.len() > 254
        || !normalized.is_ascii()
        || normalized.chars().any(char::is_control)
        || normalized.matches('@').count() != 1
        || normalized.starts_with('@')
        || normalized.ends_with('@')
        || normalized.contains(' ')
    {
        return Err(EmailChangeError::InvalidEmail);
    }

    let (local, domain) = normalized
        .split_once('@')
        .expect("exactly one @ was validated");
    let valid_local = !local.is_empty()
        && local.len() <= 64
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~.".contains(&byte));
    let valid_domain = domain.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    });
    if !valid_local || !valid_domain || !domain.contains('.') {
        return Err(EmailChangeError::InvalidEmail);
    }
    Ok(normalized)
}

fn parse_token_hash(token: &str) -> Option<[u8; 32]> {
    let encoded = token.strip_prefix(TOKEN_PREFIX)?;
    if encoded.len() != 43 {
        return None;
    }
    let bytes = BASE64URL_NOPAD.decode(encoded.as_bytes()).ok()?;
    if bytes.len() != TOKEN_BYTES {
        return None;
    }
    Some(Sha256::digest(token.as_bytes()).into())
}

#[cfg(test)]
mod tests {
    use super::{EmailChangeError, normalize_email, validate_display_name};

    #[test]
    fn normalizes_email_and_rejects_ambiguous_values() {
        assert_eq!(
            normalize_email("  Person@Example.test ").unwrap(),
            "person@example.test"
        );
        for value in [
            "",
            "@example.test",
            "person@",
            "a b@example.test",
            "a@@b.test",
            "a@b..test",
            "a@-bad.test",
        ] {
            assert!(matches!(
                normalize_email(value),
                Err(EmailChangeError::InvalidEmail)
            ));
        }
    }

    #[test]
    fn email_change_tokens_require_the_expected_prefix_and_entropy_encoding() {
        use super::parse_token_hash;
        assert!(parse_token_hash("").is_none());
        assert!(parse_token_hash("am_pw_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").is_none());
        assert!(parse_token_hash("am_ec_short").is_none());
        assert!(parse_token_hash(&format!("am_ec_{}", "A".repeat(43))).is_some());
    }

    #[test]
    fn display_name_validation_rejects_controls_and_blank_values() {
        for value in ["", "  ", "name\nadmin", "x".repeat(81).as_str()] {
            assert!(matches!(
                validate_display_name(value),
                Err(EmailChangeError::InvalidDisplayName)
            ));
        }
        assert_eq!(
            validate_display_name("  Player One  ").unwrap(),
            "Player One"
        );
    }
}
