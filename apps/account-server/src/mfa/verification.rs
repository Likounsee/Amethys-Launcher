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

/// Verify an active factor and atomically consume its accepted time step.
///
/// Returns false for unknown, inactive, cross-account, suspended-account,
/// invalid-code, or replay cases. The account ID must come from the trusted
/// authentication challenge/session context, never directly from an
/// untrusted client field.
pub async fn verify_active_totp(
    pool: &PgPool,
    key_ring: &TotpKeyRing,
    account_id: Uuid,
    credential_id: Uuid,
    submitted_code: &str,
) -> Result<bool, TotpVerificationError> {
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
        return Ok(false);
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
        return Ok(false);
    };

    consume_totp_step(pool, credential_id, matched_step)
        .await
        .map_err(TotpVerificationError::from)
}
