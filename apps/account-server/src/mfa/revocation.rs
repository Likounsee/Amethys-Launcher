//! MFA factor revocation with last-factor protection and transactional audit.

use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use super::has_recent_mfa_reauthentication;

#[derive(Debug, Error)]
pub enum TotpRevocationError {
    #[error("recent MFA reauthentication is required")]
    RecentAuthenticationRequired,
    #[error("the last active MFA factor cannot be revoked")]
    LastActiveFactorRequired,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
}

/// Revoke an active TOTP factor without allowing an account to lose its last
/// active MFA factor. The supplied reauthentication timestamp must come from
/// trusted session state after a successful strong MFA challenge.
pub async fn revoke_totp_factor(
    pool: &PgPool,
    account_id: Uuid,
    credential_id: Uuid,
    reauthenticated_at_unix: i64,
) -> Result<bool, TotpRevocationError> {
    if !has_recent_mfa_reauthentication(reauthenticated_at_unix) {
        return Err(TotpRevocationError::RecentAuthenticationRequired);
    }

    let mut transaction = pool.begin().await?;

    // Account-first locking serializes all factor changes for this account.
    let locked_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;

    if locked_account.is_none() {
        transaction.rollback().await?;
        return Ok(false);
    }

    let active_factor_ids = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM mfa_credentials \
         WHERE account_id = $1 AND kind = 'totp' AND status = 'active' \
         ORDER BY id FOR UPDATE",
    )
    .bind(account_id)
    .fetch_all(&mut *transaction)
    .await?;

    if !active_factor_ids.contains(&credential_id) {
        transaction.rollback().await?;
        return Ok(false);
    }

    let target_kind = sqlx::query_scalar::<_, String>(
        "SELECT kind FROM mfa_credentials \
         WHERE id = $1 AND account_id = $2 AND status = 'active'",
    )
    .bind(credential_id)
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;

    if target_kind.as_deref() != Some("totp") {
        transaction.rollback().await?;
        return Ok(false);
    }

    // Password login always offers TOTP as the recovery factor. A passkey is
    // an additional alternative, not a replacement for the account's final TOTP.
    if active_factor_ids.len() <= 1 {
        transaction.rollback().await?;
        return Err(TotpRevocationError::LastActiveFactorRequired);
    }

    let result = sqlx::query(
        "UPDATE mfa_credentials \
         SET status = 'revoked', revoked_at = NOW() \
         WHERE id = $1 AND account_id = $2 AND kind = 'totp' AND status = 'active'",
    )
    .bind(credential_id)
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    if result.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(false);
    }

    sqlx::query("DELETE FROM totp_credentials WHERE mfa_credential_id = $1")
        .bind(credential_id)
        .execute(&mut *transaction)
        .await?;

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'mfa.totp.revoked', \
                 jsonb_build_object('credential_id', $3::TEXT))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(credential_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(true)
}
