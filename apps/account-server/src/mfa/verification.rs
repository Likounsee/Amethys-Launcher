//! Active TOTP factor verification for login and step-up authentication.

use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::{PgPool, Row};
use thiserror::Error;
use uuid::Uuid;

use super::{
    repository::{TotpPersistenceError, consume_totp_step},
    secret::{SecretError, TotpKeyRing},
    totp::{TotpAlgorithm, TotpDigits, TotpError, verify_code},
};

const TOTP_ACCEPTED_WINDOW: u8 = 1;

/// Errors that prevent a TOTP factor from being verified.
#[derive(Debug, Error)]
pub enum TotpVerificationError {
    #[error("stored TOTP configuration is invalid")]
    InvalidStoredConfiguration,
    #[error("system clock is before the Unix epoch")]
    InvalidSystemClock,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("TOTP secret operation failed")]
    Secret(#[from] SecretError),
    #[error("TOTP verification parameters are invalid")]
    Verification(#[from] TotpError),
    #[error("TOTP replay-protection persistence failed")]
    Persistence(#[from] TotpPersistenceError),
}

/// An unforgeable proof that a specific TOTP factor was successfully verified.
/// Its fields and constructor are private; callers can obtain it only by
/// completing active-factor verification.
pub(crate) struct VerifiedTotpAuthentication {
    pub(crate) account_id: Uuid,
    pub(crate) credential_id: Uuid,
    pub(crate) authenticated_at_unix: i64,
}

/// Verify and consume a TOTP step, returning a proof suitable for one session
/// issuance. The proof cannot be constructed from client-supplied IDs or times.
pub(crate) async fn verify_active_totp_for_session(
    pool: &PgPool,
    key_ring: &TotpKeyRing,
    account_id: Uuid,
    credential_id: Uuid,
    submitted_code: &str,
) -> Result<Option<VerifiedTotpAuthentication>, TotpVerificationError> {
    let Some(authenticated_at_unix) =
        verify_totp_and_consume(pool, key_ring, account_id, credential_id, submitted_code).await?
    else {
        return Ok(None);
    };

    Ok(Some(VerifiedTotpAuthentication {
        account_id,
        credential_id,
        authenticated_at_unix,
    }))
}

/// Verify an active factor and atomically consume its accepted time step.
pub async fn verify_active_totp(
    pool: &PgPool,
    key_ring: &TotpKeyRing,
    account_id: Uuid,
    credential_id: Uuid,
    submitted_code: &str,
) -> Result<bool, TotpVerificationError> {
    Ok(
        verify_totp_and_consume(pool, key_ring, account_id, credential_id, submitted_code)
            .await?
            .is_some(),
    )
}

async fn verify_totp_and_consume(
    pool: &PgPool,
    key_ring: &TotpKeyRing,
    account_id: Uuid,
    credential_id: Uuid,
    submitted_code: &str,
) -> Result<Option<i64>, TotpVerificationError> {
    let row = sqlx::query(
        "SELECT t.encrypted_secret, t.encryption_key_version, t.algorithm, \
                t.digits, t.period_seconds \
         FROM mfa_credentials AS m \
         INNER JOIN accounts AS a ON a.id = m.account_id \
         INNER JOIN totp_credentials AS t ON t.mfa_credential_id = m.id \
         WHERE m.id = $1 AND m.account_id = $2 AND m.kind = 'totp' \
           AND m.status = 'active' AND a.status = 'active'",
    )
    .bind(credential_id)
    .bind(account_id)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };

    let encrypted_secret: Vec<u8> = row.try_get("encrypted_secret")?;
    let key_version: String = row.try_get("encryption_key_version")?;
    let algorithm: String = row.try_get("algorithm")?;
    let digits: i16 = row.try_get("digits")?;
    let period_seconds: i16 = row.try_get("period_seconds")?;

    let algorithm = match algorithm.as_str() {
        "SHA1" => TotpAlgorithm::Sha1,
        "SHA256" => TotpAlgorithm::Sha256,
        "SHA512" => TotpAlgorithm::Sha512,
        _ => return Err(TotpVerificationError::InvalidStoredConfiguration),
    };
    let digits = match digits {
        6 => TotpDigits::Six,
        8 => TotpDigits::Eight,
        _ => return Err(TotpVerificationError::InvalidStoredConfiguration),
    };
    let period_seconds = u64::try_from(period_seconds)
        .map_err(|_| TotpVerificationError::InvalidStoredConfiguration)?;

    let secret = key_ring.decrypt(&key_version, credential_id, &encrypted_secret)?;
    let unix_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| TotpVerificationError::InvalidSystemClock)?
        .as_secs();

    let Some(matched_step) = verify_code(
        secret.as_slice(),
        submitted_code,
        unix_time,
        period_seconds,
        algorithm,
        digits,
        TOTP_ACCEPTED_WINDOW,
    )?
    else {
        return Ok(None);
    };

    let consumed = consume_totp_step(pool, credential_id, matched_step)
        .await
        .map_err(TotpVerificationError::from)?;
    if !consumed {
        return Ok(None);
    }

    let authenticated_at_unix =
        i64::try_from(unix_time).map_err(|_| TotpVerificationError::InvalidSystemClock)?;
    Ok(Some(authenticated_at_unix))
}
