//! Pending account registration and one-time email ownership proofs.
//!
//! The delivery layer receives a six-digit verification code exactly once.
//! Only a server-keyed HMAC digest is persisted. Email verification deliberately does
//! not activate an account: initial MFA enrollment must be completed separately.

use data_encoding::BASE64URL_NOPAD;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    auth::password::{PasswordError, hash_password, verify_password},
    mail_outbox::{MailKind, MailOutboxError, enqueue_in_transaction},
    mfa::secret::TotpKeyRing,
};

const EMAIL_CODE_CONTEXT: &[u8] = b"amethys/account/email-verification/v1";
const TOKEN_BYTES: usize = 32;
const TOKEN_LIFETIME_MINUTES: i64 = 5;
const ABANDONED_UNVERIFIED_REGISTRATION_MINUTES: i64 = 15;
const ONBOARDING_TOKEN_PREFIX: &str = "am_on_";
const ONBOARDING_TOKEN_LIFETIME_MINUTES: i32 = 15;

#[derive(Debug, Error)]
pub enum RegistrationError {
    #[error("email address is invalid")]
    InvalidEmail,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("password credential operation failed")]
    Password(#[from] PasswordError),
    #[error("operating-system random generator failed")]
    RandomFailure,
    #[error("email verification key is not configured")]
    MissingProofKey,
    #[error("profile identity is invalid")]
    InvalidProfile,
    #[error("account handle is already taken")]
    HandleTaken,
    #[error("durable email enqueue failed")]
    MailOutbox(#[from] MailOutboxError),
}

pub struct PendingRegistration {
    pub account_id: Uuid,
    pub verification_code: Zeroizing<String>,
    pub expires_at_unix: i64,
}

/// One-time proof scoped exclusively to the first MFA enrollment.
pub struct EmailVerification {
    pub account_id: Uuid,
    pub onboarding_token: Zeroizing<String>,
    pub expires_at_unix: i64,
}

/// Public and minimal personal details collected during account registration.
pub struct PersonalRegistrationProfile<'a> {
    pub display_name: &'a str,
    pub handle: &'a str,
    pub first_name: &'a str,
    pub last_name: &'a str,
    pub age_band: &'a str,
}

/// Create a pending account and its first password credential atomically.
/// Returns None when the normalized address is already registered; callers
/// should return the same public response for both outcomes.
/// Legacy entry point retained for source compatibility. Registration must
/// use the durable encrypted outbox and a configured proof key; fail before
/// hashing the password or touching the database when that configuration is
/// absent.
#[deprecated(note = "use register_pending_account_with_outbox with a configured key ring")]
pub async fn register_pending_account(
    _pool: &PgPool,
    _email: &str,
    _password: &str,
) -> Result<Option<PendingRegistration>, RegistrationError> {
    Err(RegistrationError::MissingProofKey)
}

pub async fn register_pending_account_with_outbox(
    pool: &PgPool,
    email: &str,
    password: &str,
    keyring: &TotpKeyRing,
) -> Result<Option<PendingRegistration>, RegistrationError> {
    register_pending_account_inner(pool, email, password, Some(keyring), None, None).await
}

/// Register an account and reserve its public identity in the same transaction.
/// Display names may repeat; account handles are unique case-insensitively.
/// Register a pending account with a public identity and minimal personal details.
pub async fn register_pending_account_with_personal_profile_and_outbox(
    pool: &PgPool,
    email: &str,
    password: &str,
    profile: PersonalRegistrationProfile<'_>,
    keyring: &TotpKeyRing,
) -> Result<Option<PendingRegistration>, RegistrationError> {
    let (first_name, last_name, age_band) = validate_personal_profile(
        profile.first_name,
        profile.last_name,
        profile.age_band,
    )?;
    register_pending_account_inner(
        pool,
        email,
        password,
        Some(keyring),
        Some((profile.display_name, profile.handle)),
        Some((first_name, last_name, age_band)),
    )
    .await
}

pub async fn register_pending_account_with_profile_and_outbox(
    pool: &PgPool,
    email: &str,
    password: &str,
    display_name: &str,
    handle: &str,
    keyring: &TotpKeyRing,
) -> Result<Option<PendingRegistration>, RegistrationError> {
    register_pending_account_inner(
        pool,
        email,
        password,
        Some(keyring),
        Some((display_name, handle)),
        None,
    )
    .await
}

fn validate_personal_profile<'a>(
    first_name: &'a str,
    last_name: &'a str,
    age_band: &'a str,
) -> Result<(&'a str, &'a str, &'a str), RegistrationError> {
    if first_name.chars().any(char::is_control) || last_name.chars().any(char::is_control) {
        return Err(RegistrationError::InvalidProfile);
    }
    let first_name = first_name.trim();
    let last_name = last_name.trim();
    if !(1..=80).contains(&first_name.chars().count())
        || !(1..=80).contains(&last_name.chars().count())
        || !matches!(age_band, "under_13" | "13_15" | "16_17" | "18_plus")
    {
        return Err(RegistrationError::InvalidProfile);
    }
    Ok((first_name, last_name, age_band))
}

async fn register_pending_account_inner(
    pool: &PgPool,
    email: &str,
    password: &str,
    mail_keyring: Option<&TotpKeyRing>,
    profile: Option<(&str, &str)>,
    personal: Option<(&str, &str, &str)>,
) -> Result<Option<PendingRegistration>, RegistrationError> {
    let email = normalize_email(email)?;
    if let Some((display_name, handle)) = profile {
        let display_name = display_name.trim();
        let handle = handle.trim();
        if display_name.is_empty()
            || display_name.chars().count() > 80
            || display_name.chars().any(char::is_control)
            || !(3..=24).contains(&handle.chars().count())
            || !handle
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(RegistrationError::InvalidProfile);
        }
    }
    let password_hash = hash_password(password)?;
    let account_id = Uuid::new_v4();

    let token = generate_email_code()?;
    let token_hash = proof_digest(mail_keyring, token.as_bytes())?;

    let mut transaction = pool.begin().await?;

    // Release addresses held by abandoned registrations only when ownership
    // was never verified. Verified pending accounts keep their reservation
    // while the user completes the initial MFA enrollment.
    sqlx::query(
        "DELETE FROM accounts \
         WHERE status = 'pending' AND email_verified_at IS NULL \
           AND created_at < NOW() - make_interval(mins => $1)",
    )
    .bind(ABANDONED_UNVERIFIED_REGISTRATION_MINUTES as i32)
    .execute(&mut *transaction)
    .await?;

    let inserted_account = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO accounts (id, email_normalized, status) \
         VALUES ($1, $2, 'pending') \
         ON CONFLICT (email_normalized) DO NOTHING RETURNING id",
    )
    .bind(account_id)
    .bind(&email)
    .fetch_optional(&mut *transaction)
    .await?;

    if inserted_account.is_none() {
        transaction.rollback().await?;
        return Ok(None);
    }

    if let Some((display_name, handle)) = profile {
        let handle_taken = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM account_profiles WHERE lower(handle) = lower($1))",
        )
        .bind(handle.trim())
        .fetch_one(&mut *transaction)
        .await?;
        if handle_taken {
            transaction.rollback().await?;
            return Err(RegistrationError::HandleTaken);
        }
        sqlx::query("UPDATE accounts SET display_name = $2 WHERE id = $1")
            .bind(account_id)
            .bind(display_name.trim())
            .execute(&mut *transaction)
            .await?;
        let handle_update =
            sqlx::query("UPDATE account_profiles SET handle = $2 WHERE account_id = $1")
                .bind(account_id)
                .bind(handle.trim())
                .execute(&mut *transaction)
                .await;
        if let Err(error) = handle_update {
            transaction.rollback().await?;
            if let sqlx::Error::Database(database_error) = &error
                && database_error.code().as_deref() == Some("23505")
            {
                return Err(RegistrationError::HandleTaken);
            }
            return Err(RegistrationError::Database(error));
        }
    }

    if let Some((first_name, last_name, age_band)) = personal {
        sqlx::query(
            "UPDATE accounts SET first_name = $2, last_name = $3, age_band = $4 WHERE id = $1",
        )
        .bind(account_id)
        .bind(first_name)
        .bind(last_name)
        .bind(age_band)
        .execute(&mut *transaction)
        .await?;
    }

    sqlx::query("INSERT INTO password_credentials (account_id, password_hash) VALUES ($1, $2)")
        .bind(account_id)
        .bind(password_hash.as_str())
        .execute(&mut *transaction)
        .await?;

    let expires_at_unix = sqlx::query_scalar::<_, i64>(
        "INSERT INTO account_email_verification_tokens (id, account_id, token_hash, expires_at) \
         VALUES ($1, $2, $3, NOW() + make_interval(mins => $4)) \
         RETURNING FLOOR(EXTRACT(EPOCH FROM expires_at))::BIGINT",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(token_hash.as_slice())
    .bind(TOKEN_LIFETIME_MINUTES as i32)
    .fetch_one(&mut *transaction)
    .await?;

    if let Some(keyring) = mail_keyring {
        enqueue_in_transaction(
            &mut transaction,
            keyring,
            account_id,
            MailKind::Verification,
            &email,
            token.as_str(),
            expires_at_unix,
        )
        .await?;
    }

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type) \
         VALUES ($1, $2, 'account.registration.started')",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;

    Ok(Some(PendingRegistration {
        account_id,
        verification_code: token,
        expires_at_unix,
    }))
}

/// Issue a fresh verification proof for an existing, still-pending account.
/// Previous unconsumed proofs are invalidated in the same transaction.
/// Legacy entry point retained for source compatibility. Resends require
/// durable encrypted outbox delivery and a configured proof key.
#[deprecated(note = "use resend_email_verification_with_outbox with a configured key ring")]
pub async fn resend_email_verification(
    _pool: &PgPool,
    _email: &str,
) -> Result<Option<PendingRegistration>, RegistrationError> {
    Err(RegistrationError::MissingProofKey)
}

pub async fn resend_email_verification_with_outbox(
    pool: &PgPool,
    email: &str,
    keyring: &TotpKeyRing,
) -> Result<Option<PendingRegistration>, RegistrationError> {
    resend_email_verification_inner(pool, email, Some(keyring)).await
}

async fn resend_email_verification_inner(
    pool: &PgPool,
    email: &str,
    mail_keyring: Option<&TotpKeyRing>,
) -> Result<Option<PendingRegistration>, RegistrationError> {
    let email = normalize_email(email)?;
    let token = generate_email_code()?;
    let token_hash = proof_digest(mail_keyring, token.as_bytes())?;

    let mut transaction = pool.begin().await?;
    let account_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE email_normalized = $1 \
         AND status = 'pending' AND email_verified_at IS NULL FOR UPDATE",
    )
    .bind(&email)
    .fetch_optional(&mut *transaction)
    .await?;

    let Some(account_id) = account_id else {
        transaction.rollback().await?;
        return Ok(None);
    };

    sqlx::query(
        "UPDATE account_email_verification_tokens SET consumed_at = NOW() \
         WHERE account_id = $1 AND consumed_at IS NULL",
    )
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    let expires_at_unix = sqlx::query_scalar::<_, i64>(
        "INSERT INTO account_email_verification_tokens (id, account_id, token_hash, expires_at) \
         VALUES ($1, $2, $3, NOW() + make_interval(mins => $4)) \
         RETURNING FLOOR(EXTRACT(EPOCH FROM expires_at))::BIGINT",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(token_hash.as_slice())
    .bind(TOKEN_LIFETIME_MINUTES as i32)
    .fetch_one(&mut *transaction)
    .await?;

    if let Some(keyring) = mail_keyring {
        enqueue_in_transaction(
            &mut transaction,
            keyring,
            account_id,
            MailKind::Verification,
            &email,
            token.as_str(),
            expires_at_unix,
        )
        .await?;
    }

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type) \
         VALUES ($1, $2, 'account.email.verification_resent')",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(Some(PendingRegistration {
        account_id,
        verification_code: token,
        expires_at_unix,
    }))
}

/// Re-issue the initial-MFA bootstrap proof after email verification when the
/// previous proof expired or the client lost it. Requires the pending account
/// password; the old proof is invalidated atomically.
pub async fn renew_initial_mfa_onboarding(
    pool: &PgPool,
    email: &str,
    password: &str,
) -> Result<Option<EmailVerification>, RegistrationError> {
    let email = normalize_email(email)?;
    let mut transaction = pool.begin().await?;
    let row = sqlx::query(
        "SELECT a.id, p.password_hash FROM accounts AS a \
         INNER JOIN password_credentials AS p ON p.account_id = a.id \
         WHERE a.email_normalized = $1 AND a.status = 'pending' \
           AND a.email_verified_at IS NOT NULL FOR UPDATE OF a, p",
    )
    .bind(&email)
    .fetch_optional(&mut *transaction)
    .await?;

    let Some(row) = row else {
        transaction.rollback().await?;
        match hash_password(password) {
            Ok(_dummy_hash) => {}
            Err(PasswordError::InvalidPassword) => return Ok(None),
            Err(error) => return Err(RegistrationError::Password(error)),
        }
        return Ok(None);
    };

    let account_id: Uuid = sqlx::Row::try_get(&row, "id")?;
    let password_hash: String = sqlx::Row::try_get(&row, "password_hash")?;
    if !verify_password(password, &password_hash) {
        transaction.rollback().await?;
        return Ok(None);
    }

    let mut random = Zeroizing::new([0_u8; TOKEN_BYTES]);
    getrandom::fill(&mut *random).map_err(|_| RegistrationError::RandomFailure)?;
    let onboarding_token = Zeroizing::new(format!(
        "{ONBOARDING_TOKEN_PREFIX}{}",
        BASE64URL_NOPAD.encode(&*random)
    ));
    let onboarding_hash = Sha256::digest(onboarding_token.as_bytes());

    sqlx::query(
        "UPDATE account_onboarding_tokens SET consumed_at = NOW() \
         WHERE account_id = $1 AND consumed_at IS NULL",
    )
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    let expires_at_unix = sqlx::query_scalar::<_, i64>(
        "INSERT INTO account_onboarding_tokens (id, account_id, token_hash, expires_at) \
         VALUES ($1, $2, $3, NOW() + make_interval(mins => $4)) \
         RETURNING FLOOR(EXTRACT(EPOCH FROM expires_at))::BIGINT",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(onboarding_hash.as_slice())
    .bind(ONBOARDING_TOKEN_LIFETIME_MINUTES)
    .fetch_one(&mut *transaction)
    .await?;

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type) \
         VALUES ($1, $2, 'account.initial_mfa.onboarding_resent')",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(Some(EmailVerification {
        account_id,
        onboarding_token,
        expires_at_unix,
    }))
}

/// Consume an email proof once and issue a separate, short-lived token
/// restricted to initial MFA enrollment. The account remains pending.
pub async fn verify_email_token(
    pool: &PgPool,
    email: &str,
    code: &str,
    keyring: &TotpKeyRing,
) -> Result<Option<EmailVerification>, RegistrationError> {
    let email = normalize_email(email)?;
    let Some(token_hash) = parse_and_hash_code(code, keyring) else {
        return Ok(None);
    };

    let mut random = Zeroizing::new([0_u8; TOKEN_BYTES]);
    getrandom::fill(&mut *random).map_err(|_| RegistrationError::RandomFailure)?;
    let onboarding_token = Zeroizing::new(format!(
        "{ONBOARDING_TOKEN_PREFIX}{}",
        BASE64URL_NOPAD.encode(&*random)
    ));
    let onboarding_hash = Sha256::digest(onboarding_token.as_bytes());

    let mut transaction = pool.begin().await?;
    let matched_proof = sqlx::query_as::<_, (Uuid, Vec<u8>)>(
        "SELECT proof.account_id, proof.token_hash FROM account_email_verification_tokens AS proof \\
         INNER JOIN accounts AS account ON account.id = proof.account_id \\
         WHERE proof.token_hash = $1 AND account.email_normalized = $2 \\
           AND proof.consumed_at IS NULL AND proof.expires_at > NOW() FOR UPDATE OF proof",
    )
    .bind(token_hash.as_slice())
    .bind(&email)
    .fetch_optional(&mut *transaction)
    .await?;

    let Some((account_id, matched_token_hash)) = matched_proof else {
        transaction.rollback().await?;
        return Ok(None);
    };

    let updated = sqlx::query(
        "UPDATE accounts SET email_verified_at = NOW(), updated_at = NOW() \
         WHERE id = $1 AND status = 'pending' AND email_verified_at IS NULL",
    )
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    if updated.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(None);
    }

    let consumed = sqlx::query(
        "UPDATE account_email_verification_tokens SET consumed_at = NOW() \
         WHERE token_hash = $1 AND consumed_at IS NULL AND expires_at > NOW()",
    )
    .bind(matched_token_hash.as_slice())
    .execute(&mut *transaction)
    .await?;
    if consumed.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(None);
    }

    let expires_at_unix = sqlx::query_scalar::<_, i64>(
        "INSERT INTO account_onboarding_tokens (id, account_id, token_hash, expires_at) \
         VALUES ($1, $2, $3, NOW() + make_interval(mins => $4)) \
         RETURNING FLOOR(EXTRACT(EPOCH FROM expires_at))::BIGINT",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(onboarding_hash.as_slice())
    .bind(ONBOARDING_TOKEN_LIFETIME_MINUTES)
    .fetch_one(&mut *transaction)
    .await?;

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type) \
         VALUES ($1, $2, 'account.email.verified')",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(Some(EmailVerification {
        account_id,
        onboarding_token,
        expires_at_unix,
    }))
}

fn normalize_email(email: &str) -> Result<String, RegistrationError> {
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
        return Err(RegistrationError::InvalidEmail);
    }
    Ok(normalized)
}

fn generate_email_code() -> Result<Zeroizing<String>, RegistrationError> {
    loop {
        let mut bytes = [0_u8; 4];
        getrandom::fill(&mut bytes).map_err(|_| RegistrationError::RandomFailure)?;
        let value = u32::from_be_bytes(bytes);
        if value < 4_294_000_000 {
            return Ok(Zeroizing::new(format!("{:06}", value % 1_000_000)));
        }
    }
}

fn proof_digest(keyring: Option<&TotpKeyRing>, code: &[u8]) -> Result<[u8; 32], RegistrationError> {
    match keyring {
        Some(keyring) => keyring
            .mac_with_context(EMAIL_CODE_CONTEXT, code)
            .map_err(|_| RegistrationError::RandomFailure),
        None => Err(RegistrationError::MissingProofKey),
    }
}

fn parse_and_hash_code(code: &str, keyring: &TotpKeyRing) -> Option<[u8; 32]> {
    if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    keyring
        .mac_with_context(EMAIL_CODE_CONTEXT, code.as_bytes())
        .ok()
}

#[cfg(test)]
mod tests {
    use super::{
        generate_email_code, normalize_email, parse_and_hash_code, validate_personal_profile,
    };
    use crate::mfa::secret::{TotpKeyRing, TotpSecretKey};

    #[test]
    fn normalizes_email_without_accepting_malformed_addresses() {
        assert_eq!(
            normalize_email("  Player@Example.COM ").expect("valid address"),
            "player@example.com"
        );
        assert!(normalize_email("not-an-email").is_err());
        assert!(normalize_email("player@localhost").is_err());
        assert!(normalize_email("player@@example.com").is_err());
    }

    #[test]
    fn personal_profile_accepts_supported_age_bands_and_trims_names() {
        assert_eq!(
            validate_personal_profile(" Ada ", " Lovelace ", "18_plus").unwrap(),
            ("Ada", "Lovelace", "18_plus")
        );
        for band in ["under_13", "13_15", "16_17", "18_plus"] {
            assert!(validate_personal_profile("A", "B", band).is_ok());
        }
    }

    #[test]
    fn personal_profile_rejects_empty_control_or_oversized_names_and_unknown_age() {
        assert!(validate_personal_profile("", "Smith", "18_plus").is_err());
        assert!(validate_personal_profile("Ada\n", "Smith", "18_plus").is_err());
        assert!(validate_personal_profile("A".repeat(81).as_str(), "Smith", "18_plus").is_err());
        assert!(validate_personal_profile("Ada", "Smith", "exact_birth_date").is_err());
    }

    #[test]
    fn email_verification_codes_are_six_digits_and_require_a_keyed_digest() {
        let ring = TotpKeyRing::new("test-v1", [TotpSecretKey::new("test-v1", [7; 32])])
            .expect("construct test email proof key ring");
        let code = generate_email_code().unwrap();
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|byte| byte.is_ascii_digit()));
        assert!(parse_and_hash_code(code.as_str(), &ring).is_some());
        assert!(parse_and_hash_code("12345", &ring).is_none());
        assert!(parse_and_hash_code("1234567", &ring).is_none());
        assert!(parse_and_hash_code("12a456", &ring).is_none());
    }
}
