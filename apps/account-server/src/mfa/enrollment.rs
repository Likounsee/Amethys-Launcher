//! TOTP enrollment application service.
//!
//! The caller must pass the account ID from an authenticated session. This
//! module is deliberately not exposed as an HTTP route until session
//! authentication and authorization middleware are implemented.

use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::{PgPool, Row};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    provisioning::{ProvisioningError, build_otpauth_uri},
    repository::{TotpPersistenceError, activate_totp_enrollment},
    secret::{SecretError, TotpKeyRing, TotpSecretKey},
    totp::{TotpAlgorithm, TotpDigits, TotpError, verify_code},
};

const TOTP_PERIOD_SECONDS: u64 = 30;
const MAX_REAUTH_AGE_SECONDS: u64 = 5 * 60;
const TOTP_ACCEPTED_WINDOW: u8 = 1;

#[derive(Debug, Error)]
pub enum EnrollmentError {
    #[error("TOTP key ring is not configured")]
    KeyRingUnavailable,
    #[error("account is unavailable for MFA enrollment")]
    AccountUnavailable,
    #[error("recent MFA reauthentication is required")]
    RecentAuthenticationRequired,
    #[error("TOTP display name must contain 1 to 80 characters")]
    InvalidDisplayName,
    #[error("system clock is before the Unix epoch")]
    InvalidSystemClock,
    #[error("stored TOTP configuration is invalid")]
    InvalidStoredConfiguration,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("TOTP secret operation failed")]
    Secret(#[from] SecretError),
    #[error("TOTP provisioning URI could not be generated")]
    Provisioning(#[from] ProvisioningError),
    #[error("TOTP verification parameters are invalid")]
    Verification(#[from] TotpError),
    #[error("TOTP enrollment persistence failed")]
    Persistence(#[from] TotpPersistenceError),
}

/// Sensitive one-time enrollment response.
///
/// otpauth_uri embeds the shared secret. Do not derive Debug, serialize it
/// into logs, persist it, or send it to any party other than the account owner.
pub struct TotpEnrollment {
    pub credential_id: Uuid,
    otpauth_uri: Zeroizing<String>,
    pub expires_at_unix: i64,
}

impl TotpEnrollment {
    /// Borrow the sensitive provisioning URI for one-time delivery.
    pub fn otpauth_uri(&self) -> &str {
        self.otpauth_uri.as_str()
    }
}

/// Create a pending TOTP factor and return its one-time provisioning URI.
///
/// The account must already exist and be active. The shared seed is encrypted
/// before it reaches PostgreSQL. Pending TOTP enrollments expire after five
/// minutes; expired pending rows are removed when a new enrollment begins.
pub async fn begin_totp_enrollment(
    pool: &PgPool,
    key_ring: Option<&TotpKeyRing>,
    account_id: Uuid,
    reauthenticated_at_unix: i64,
    display_name: &str,
    account_label: &str,
) -> Result<TotpEnrollment, EnrollmentError> {
    validate_recent_authentication(reauthenticated_at_unix)?;
    let key_ring = key_ring.ok_or(EnrollmentError::KeyRingUnavailable)?;
    let display_name = display_name.trim();
    if display_name.is_empty() || display_name.chars().count() > 80 {
        return Err(EnrollmentError::InvalidDisplayName);
    }

    let credential_id = Uuid::new_v4();
    let (secret, secret_base32) = TotpSecretKey::generate_secret()?;
    let secret_base32 = Zeroizing::new(secret_base32);
    let (key_version, encrypted_secret) = key_ring.encrypt(credential_id, secret.as_slice())?;
    let otpauth_uri = build_otpauth_uri(
        "Amethys",
        account_label,
        secret_base32.as_str(),
        TOTP_PERIOD_SECONDS,
        TotpAlgorithm::Sha1,
        TotpDigits::Six,
    )?;

    let mut transaction = pool.begin().await?;

    sqlx::query(
        "DELETE FROM mfa_credentials \
         WHERE account_id = $1 AND kind = 'totp' AND status = 'pending' \
           AND enrollment_expires_at <= NOW()",
    )
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    let expires_at_unix = sqlx::query_scalar::<_, i64>(
        "INSERT INTO mfa_credentials \
            (id, account_id, kind, display_name, status, enrollment_expires_at) \
         SELECT $1, id, 'totp', $3, 'pending', NOW() + INTERVAL '5 minutes' \
         FROM accounts WHERE id = $2 AND status = 'active' \
         RETURNING FLOOR(EXTRACT(EPOCH FROM enrollment_expires_at))::BIGINT",
    )
    .bind(credential_id)
    .bind(account_id)
    .bind(display_name)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(EnrollmentError::AccountUnavailable)?;

    sqlx::query(
        "INSERT INTO totp_credentials \
            (mfa_credential_id, encrypted_secret, encryption_key_version, \
             algorithm, digits, period_seconds) \
         VALUES ($1, $2, $3, 'SHA1', 6, $4)",
    )
    .bind(credential_id)
    .bind(encrypted_secret)
    .bind(key_version)
    .bind(i16::try_from(TOTP_PERIOD_SECONDS).expect("30 fits in SMALLINT"))
    .execute(&mut *transaction)
    .await?;

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'mfa.totp.enrollment_started', \
                 jsonb_build_object('credential_id', $3::TEXT))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(credential_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;

    Ok(TotpEnrollment {
        credential_id,
        otpauth_uri: Zeroizing::new(otpauth_uri),
        expires_at_unix,
    })
}

fn validate_recent_authentication(reauthenticated_at_unix: i64) -> Result<(), EnrollmentError> {
    let reauthenticated_at = u64::try_from(reauthenticated_at_unix)
        .map_err(|_| EnrollmentError::RecentAuthenticationRequired)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| EnrollmentError::InvalidSystemClock)?
        .as_secs();

    if reauthenticated_at > now || now - reauthenticated_at > MAX_REAUTH_AGE_SECONDS {
        return Err(EnrollmentError::RecentAuthenticationRequired);
    }

    Ok(())
}

/// Confirm the first authenticator code and atomically activate the factor.
///
/// Returns false for an invalid code, an unknown factor, a factor belonging to
/// another account, an expired enrollment, or an already-consumed confirmation.
/// The accepted TOTP step is stored in the same transaction as activation.
pub async fn confirm_totp_enrollment(
    pool: &PgPool,
    key_ring: &TotpKeyRing,
    account_id: Uuid,
    credential_id: Uuid,
    submitted_code: &str,
) -> Result<bool, EnrollmentError> {
    let row = sqlx::query(
        "SELECT t.encrypted_secret, t.encryption_key_version, t.algorithm, \
                t.digits, t.period_seconds \
         FROM mfa_credentials AS m \
         INNER JOIN accounts AS a ON a.id = m.account_id \
         INNER JOIN totp_credentials AS t ON t.mfa_credential_id = m.id \
         WHERE m.id = $1 AND m.account_id = $2 AND m.kind = 'totp' \
           AND m.status = 'pending' AND m.enrollment_expires_at > NOW() \
           AND a.status = 'active'",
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
        _ => return Err(EnrollmentError::InvalidStoredConfiguration),
    };
    let digits = match digits {
        6 => TotpDigits::Six,
        8 => TotpDigits::Eight,
        _ => return Err(EnrollmentError::InvalidStoredConfiguration),
    };
    let period_seconds =
        u64::try_from(period_seconds).map_err(|_| EnrollmentError::InvalidStoredConfiguration)?;

    let secret = key_ring.decrypt(&key_version, credential_id, &encrypted_secret)?;
    let unix_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| EnrollmentError::InvalidSystemClock)?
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

    activate_totp_enrollment(pool, credential_id, matched_step)
        .await
        .map_err(EnrollmentError::from)
}
