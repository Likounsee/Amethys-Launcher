//! PostgreSQL operations for TOTP replay protection and enrollment activation.
//!
//! The accepted time step is consumed atomically in the database. Two concurrent
//! requests carrying the same valid code cannot both succeed.

use sqlx::{PgPool, Postgres, Transaction};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum TotpPersistenceError {
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
}

/// Consume a matched TOTP step for an already active credential.
///
/// Returns false for revoked/pending credentials, unknown IDs, and replayed
/// or older time steps. The conditional UPDATE is atomic under PostgreSQL row
/// locking, including when two requests race.
pub async fn consume_totp_step(
    pool: &PgPool,
    credential_id: Uuid,
    matched_step: u64,
) -> Result<bool, TotpPersistenceError> {
    let matched_step = i64::try_from(matched_step)
        .map_err(|_| sqlx::Error::Protocol("TOTP step exceeds PostgreSQL BIGINT".into()))?;

    let mut transaction = pool.begin().await?;
    let accepted = update_step(&mut transaction, credential_id, matched_step, "active").await?;

    if accepted {
        sqlx::query(
            "UPDATE mfa_credentials SET last_used_at = NOW() \
             WHERE id = $1 AND status = 'active'",
        )
        .bind(credential_id)
        .execute(&mut *transaction)
        .await?;
    }

    transaction.commit().await?;
    Ok(accepted)
}

/// Activate a pending enrollment only if its confirmation step is fresh.
///
/// A repeated confirmation code cannot activate an enrollment twice. The
/// first accepted step is stored before the credential becomes active, in
/// the same transaction.
pub async fn activate_totp_enrollment(
    pool: &PgPool,
    credential_id: Uuid,
    matched_step: u64,
) -> Result<bool, TotpPersistenceError> {
    let matched_step = i64::try_from(matched_step)
        .map_err(|_| sqlx::Error::Protocol("TOTP step exceeds PostgreSQL BIGINT".into()))?;

    let mut transaction = pool.begin().await?;
    let accepted = update_step(&mut transaction, credential_id, matched_step, "pending").await?;

    if !accepted {
        transaction.rollback().await?;
        return Ok(false);
    }

    let result = sqlx::query(
        "UPDATE mfa_credentials \
         SET status = 'active', verified_at = NOW(), last_used_at = NOW(), \
             enrollment_expires_at = NULL \
         WHERE id = $1 AND status = 'pending' AND enrollment_expires_at > NOW()",
    )
    .bind(credential_id)
    .execute(&mut *transaction)
    .await?;

    if result.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(false);
    }

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         SELECT $1, account_id, 'mfa.totp.enrollment_activated', \
                jsonb_build_object('credential_id', $2::TEXT) \
         FROM mfa_credentials WHERE id = $2",
    )
    .bind(Uuid::new_v4())
    .bind(credential_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(true)
}

async fn update_step(
    transaction: &mut Transaction<'_, Postgres>,
    credential_id: Uuid,
    matched_step: i64,
    required_status: &'static str,
) -> Result<bool, sqlx::Error> {
    // Lock in a consistent order: account first, then its factor. This
    // serializes verification against account suspension and factor revocation.
    let account_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT a.id FROM accounts AS a \
         INNER JOIN mfa_credentials AS m ON m.account_id = a.id \
         WHERE m.id = $1 AND m.status = $2 AND a.status = 'active' \
           AND ($2 <> 'pending' OR m.enrollment_expires_at > NOW()) \
         FOR UPDATE OF a",
    )
    .bind(credential_id)
    .bind(required_status)
    .fetch_optional(&mut **transaction)
    .await?;

    let Some(account_id) = account_id else {
        return Ok(false);
    };

    let credential = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM mfa_credentials \
         WHERE id = $1 AND account_id = $2 AND status = $3 \
           AND ($3 <> 'pending' OR enrollment_expires_at > NOW()) \
         FOR UPDATE",
    )
    .bind(credential_id)
    .bind(account_id)
    .bind(required_status)
    .fetch_optional(&mut **transaction)
    .await?;

    if credential.is_none() {
        return Ok(false);
    }

    let result = sqlx::query(
        "UPDATE totp_credentials SET last_accepted_step = $2 \
         WHERE mfa_credential_id = $1 \
           AND (last_accepted_step IS NULL OR last_accepted_step < $2)",
    )
    .bind(credential_id)
    .bind(matched_step)
    .execute(&mut **transaction)
    .await?;

    Ok(result.rows_affected() == 1)
}
