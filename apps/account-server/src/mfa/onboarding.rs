//! First-factor TOTP onboarding for email-verified pending accounts.
//!
//! This path is intentionally separate from authenticated MFA enrollment:
//! it accepts only a short-lived, one-time email-verification bootstrap token.
//! It cannot be used to add factors to an already active account.

use std::time::{SystemTime, UNIX_EPOCH};

use argon2::Argon2;
use data_encoding::BASE64URL_NOPAD;
use sqlx::{PgPool, Row};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    provisioning::{ProvisioningError, build_otpauth_uri},
    secret::{SecretError, TotpKeyRing, TotpSecretKey},
    totp::{TotpAlgorithm, TotpDigits, TotpError, verify_code},
};

const TOKEN_PREFIX: &str = "am_on_";
const TOKEN_BYTES: usize = 32;
const TOTP_PERIOD_SECONDS: u64 = 30;
const TOTP_ACCEPTED_WINDOW: u8 = 1;

#[derive(Debug, Error)]
pub enum OnboardingError {
    #[error("initial MFA bootstrap proof is invalid or expired")]
    InvalidProof,
    #[error("TOTP key ring is not configured")]
    KeyRingUnavailable,
    #[error("TOTP display name must contain 1 to 80 characters")]
    InvalidDisplayName,
    #[error("another initial TOTP enrollment is already pending")]
    EnrollmentAlreadyPending,
    #[error("system clock is before the Unix epoch")]
    InvalidSystemClock,
    #[error("stored TOTP configuration is invalid")]
    InvalidStoredConfiguration,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("operating-system random generator failed")]
    RandomFailure,
    #[error("TOTP secret operation failed")]
    Secret(#[from] SecretError),
    #[error("TOTP provisioning URI could not be generated")]
    Provisioning(#[from] ProvisioningError),
    #[error("TOTP verification parameters are invalid")]
    Verification(#[from] TotpError),
}

/// Sensitive initial enrollment response. The URI embeds the TOTP secret.
pub struct InitialTotpEnrollment {
    pub credential_id: Uuid,
    otpauth_uri: Zeroizing<String>,
    pub expires_at_unix: i64,
}

impl InitialTotpEnrollment {
    pub fn otpauth_uri(&self) -> &str {
        self.otpauth_uri.as_str()
    }
}

/// Begin first-factor setup for an email-verified pending account.
pub async fn begin_initial_totp_enrollment(
    pool: &PgPool,
    key_ring: Option<&TotpKeyRing>,
    onboarding_token: &str,
    display_name: &str,
    account_label: &str,
) -> Result<InitialTotpEnrollment, OnboardingError> {
    let key_ring = key_ring.ok_or(OnboardingError::KeyRingUnavailable)?;
    let token_hash = parse_and_hash_token(onboarding_token)
        .await
        .ok_or(OnboardingError::InvalidProof)?;
    let display_name = display_name.trim();
    if display_name.is_empty()
        || display_name.chars().count() > 80
        || display_name.chars().any(char::is_control)
    {
        return Err(OnboardingError::InvalidDisplayName);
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
    let account_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT a.id FROM account_onboarding_tokens AS o \
         INNER JOIN accounts AS a ON a.id = o.account_id \
         WHERE o.token_hash = $1 AND o.consumed_at IS NULL AND o.expires_at > NOW() \
           AND a.status = 'pending' AND a.email_verified_at IS NOT NULL \
         FOR UPDATE OF a, o",
    )
    .bind(token_hash.as_slice())
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(OnboardingError::InvalidProof)?;

    let pending_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM mfa_credentials \
         WHERE account_id = $1 AND kind = 'totp' AND status = 'pending' \
           AND enrollment_expires_at > NOW()",
    )
    .bind(account_id)
    .fetch_one(&mut *transaction)
    .await?;
    if pending_count != 0 {
        return Err(OnboardingError::EnrollmentAlreadyPending);
    }

    let expires_at_unix = sqlx::query_scalar::<_, i64>(
        "INSERT INTO mfa_credentials \
            (id, account_id, kind, display_name, status, enrollment_expires_at) \
         VALUES ($1, $2, 'totp', $3, 'pending', NOW() + INTERVAL '5 minutes') \
         RETURNING FLOOR(EXTRACT(EPOCH FROM enrollment_expires_at))::BIGINT",
    )
    .bind(credential_id)
    .bind(account_id)
    .bind(display_name)
    .fetch_one(&mut *transaction)
    .await?;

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
         VALUES ($1, $2, 'account.initial_mfa.enrollment_started', \
                 jsonb_build_object('credential_id', $3::TEXT))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(credential_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(InitialTotpEnrollment {
        credential_id,
        otpauth_uri: Zeroizing::new(otpauth_uri),
        expires_at_unix,
    })
}

/// Confirm the first TOTP step, activate the factor and account, and consume
/// the bootstrap proof atomically. Concurrent/replayed confirmations fail.
pub async fn confirm_initial_totp_enrollment(
    pool: &PgPool,
    key_ring: &TotpKeyRing,
    onboarding_token: &str,
    credential_id: Uuid,
    submitted_code: &str,
) -> Result<bool, OnboardingError> {
    let token_hash = parse_and_hash_token(onboarding_token)
        .await
        .ok_or(OnboardingError::InvalidProof)?;
    let row = sqlx::query(
        "SELECT t.encrypted_secret, t.encryption_key_version, t.algorithm, \
                t.digits, t.period_seconds \
         FROM account_onboarding_tokens AS o \
         INNER JOIN accounts AS a ON a.id = o.account_id \
         INNER JOIN mfa_credentials AS m ON m.account_id = a.id \
         INNER JOIN totp_credentials AS t ON t.mfa_credential_id = m.id \
         WHERE o.token_hash = $1 AND o.consumed_at IS NULL AND o.expires_at > NOW() \
           AND a.status = 'pending' AND a.email_verified_at IS NOT NULL \
           AND m.id = $2 AND m.kind = 'totp' AND m.status = 'pending' \
           AND m.enrollment_expires_at > NOW()",
    )
    .bind(token_hash.as_slice())
    .bind(credential_id)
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
        _ => return Err(OnboardingError::InvalidStoredConfiguration),
    };
    let digits = match digits {
        6 => TotpDigits::Six,
        8 => TotpDigits::Eight,
        _ => return Err(OnboardingError::InvalidStoredConfiguration),
    };
    let period_seconds =
        u64::try_from(period_seconds).map_err(|_| OnboardingError::InvalidStoredConfiguration)?;
    let secret = key_ring.decrypt(&key_version, credential_id, &encrypted_secret)?;
    let unix_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| OnboardingError::InvalidSystemClock)?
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
    let matched_step =
        i64::try_from(matched_step).map_err(|_| OnboardingError::InvalidSystemClock)?;

    let mut transaction = pool.begin().await?;
    let account_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT a.id FROM account_onboarding_tokens AS o \
         INNER JOIN accounts AS a ON a.id = o.account_id \
         WHERE o.token_hash = $1 AND o.consumed_at IS NULL AND o.expires_at > NOW() \
           AND a.status = 'pending' AND a.email_verified_at IS NOT NULL \
         FOR UPDATE OF a, o",
    )
    .bind(token_hash.as_slice())
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(account_id) = account_id else {
        transaction.rollback().await?;
        return Ok(false);
    };

    let accepted = sqlx::query(
        "UPDATE totp_credentials SET last_accepted_step = $2 \
         WHERE mfa_credential_id = $1 AND last_accepted_step IS NULL",
    )
    .bind(credential_id)
    .bind(matched_step)
    .execute(&mut *transaction)
    .await?;
    if accepted.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(false);
    }

    let activated = sqlx::query(
        "UPDATE mfa_credentials SET status = 'active', verified_at = NOW(), \
             last_used_at = NOW(), enrollment_expires_at = NULL \
         WHERE id = $1 AND account_id = $2 AND kind = 'totp' AND status = 'pending' \
           AND enrollment_expires_at > NOW()",
    )
    .bind(credential_id)
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;
    if activated.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(false);
    }

    let account_activated = sqlx::query(
        "UPDATE accounts SET status = 'active', updated_at = NOW() \
         WHERE id = $1 AND status = 'pending' AND email_verified_at IS NOT NULL",
    )
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;
    if account_activated.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(false);
    }

    let consumed = sqlx::query(
        "UPDATE account_onboarding_tokens SET consumed_at = NOW() \
         WHERE token_hash = $1 AND account_id = $2 AND consumed_at IS NULL \
           AND expires_at > NOW()",
    )
    .bind(token_hash.as_slice())
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;
    if consumed.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(false);
    }

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'account.initial_mfa.activated', \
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

/// Hash the uniformly random 256-bit onboarding bearer token with Argon2id.
///
/// The fixed, domain-separated salt keeps the digest deterministic for indexed
/// database lookup. This is not a user-password hash: tokens are generated by
/// the OS CSPRNG and have 256 bits of entropy. Run the KDF off the async executor.
pub(crate) async fn parse_and_hash_token(token: &str) -> Option<[u8; 32]> {
    let encoded = token.strip_prefix(TOKEN_PREFIX)?;
    let decoded = BASE64URL_NOPAD.decode(encoded.as_bytes()).ok()?;
    let _: [u8; TOKEN_BYTES] = decoded.try_into().ok()?;
    let token = Zeroizing::new(token.to_owned());

    tokio::task::spawn_blocking(move || {
        let mut digest = [0_u8; 32];
        Argon2::default()
            .hash_password_into(
                token.as_bytes(),
                b"amethys/account/onboarding-token/v1",
                &mut digest,
            )
            .ok()?;
        Some(digest)
    })
    .await
    .ok()?
}

#[cfg(test)]
mod tests {
    use super::parse_and_hash_token;

    #[tokio::test]
    async fn bootstrap_proofs_require_the_exact_prefix_and_payload_size() {
        let valid = format!(
            "am_on_{}",
            data_encoding::BASE64URL_NOPAD.encode(&[7_u8; 32])
        );
        let first = parse_and_hash_token(&valid)
            .await
            .expect("valid token hash");
        let second = parse_and_hash_token(&valid)
            .await
            .expect("repeat token hash");
        assert_eq!(first, second, "token lookup hash must be deterministic");
        assert!(parse_and_hash_token("am_ev_invalid").await.is_none());
        assert!(parse_and_hash_token("am_on_short").await.is_none());
    }
}
