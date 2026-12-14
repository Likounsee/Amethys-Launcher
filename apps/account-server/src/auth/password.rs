//! Argon2id password credential primitives and persistence.

use std::time::{SystemTime, UNIX_EPOCH};

use argon2::Argon2;
use data_encoding::BASE64_NOPAD;
use sqlx::{PgPool, Row};
use subtle::ConstantTimeEq;
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::mfa::has_recent_mfa_reauthentication;

const PASSWORD_MIN_CHARACTERS: usize = 8;
const PASSWORD_MAX_CHARACTERS: usize = 128;
const PASSWORD_MAX_BYTES: usize = 1024;
const PASSWORD_SALT_BYTES: usize = 16;
const PASSWORD_HASH_BYTES: usize = 32;
const ARGON2_PHC_PREFIX: &str = "$argon2id$v=19$m=19456,t=2,p=1$";

#[derive(Debug, Error)]
pub enum PasswordError {
    #[error(
        "password must contain 8 to 128 characters, uppercase and lowercase letters, a digit, a symbol, and at most 1024 UTF-8 bytes"
    )]
    InvalidPassword,
    #[error("operating-system random generator failed")]
    RandomFailure,
    #[error("Argon2id operation failed")]
    HashFailure,
    #[error("account is unavailable")]
    AccountUnavailable,
    #[error("a password credential already exists")]
    CredentialAlreadyExists,
    #[error("current password is invalid")]
    CurrentPasswordInvalid,
    #[error("new password must differ from the current password")]
    PasswordReuse,
    #[error("recent MFA authentication is required")]
    RecentMfaAuthenticationRequired,
    #[error("system clock is before the Unix epoch")]
    InvalidSystemClock,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
}

/// Opaque proof that the supplied password was verified for an active account.
/// It expires after five minutes and is consumed when an MFA challenge starts.
pub struct VerifiedPasswordAuthentication {
    pub(crate) account_id: Uuid,
    authenticated_at_unix: i64,
}

impl VerifiedPasswordAuthentication {
    pub(crate) fn is_recent(&self) -> bool {
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return false;
        };
        let Ok(authenticated_at) = u64::try_from(self.authenticated_at_unix) else {
            return false;
        };
        now.as_secs() >= authenticated_at && now.as_secs() - authenticated_at <= 300
    }
}

/// Store the first password for an existing pending or active account.
pub async fn set_initial_password(
    pool: &PgPool,
    account_id: Uuid,
    password: &str,
) -> Result<(), PasswordError> {
    let password_hash = hash_password(password)?;
    let mut transaction = pool.begin().await?;

    let account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status IN ('pending', 'active') FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if account.is_none() {
        return Err(PasswordError::AccountUnavailable);
    }

    let inserted = sqlx::query(
        "INSERT INTO password_credentials (account_id, password_hash) VALUES ($1, $2) \
         ON CONFLICT (account_id) DO NOTHING",
    )
    .bind(account_id)
    .bind(password_hash.as_str())
    .execute(&mut *transaction)
    .await?;
    if inserted.rows_affected() != 1 {
        return Err(PasswordError::CredentialAlreadyExists);
    }

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type) \
         VALUES ($1, $2, 'account.password.created')",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(())
}

/// Verify credentials using a normalized email address. Missing, inactive, and
/// incorrect credentials all return None; missing accounts still incur an
/// Argon2id operation to reduce account-enumeration timing differences.
///
/// This function deliberately does not issue a session. The caller must create
/// a short-lived MFA pre-authentication challenge and complete a strong factor.
pub async fn verify_login_password(
    pool: &PgPool,
    email_normalized: &str,
    password: &str,
) -> Result<Option<VerifiedPasswordAuthentication>, PasswordError> {
    if password.is_empty() || password.len() > PASSWORD_MAX_BYTES {
        return Ok(None);
    }

    let row = sqlx::query(
        "SELECT a.id, p.password_hash \
         FROM accounts AS a \
         INNER JOIN password_credentials AS p ON p.account_id = a.id \
         WHERE a.email_normalized = $1 AND a.status = 'active'",
    )
    .bind(email_normalized)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        burn_password_verification(password)?;
        return Ok(None);
    };

    let account_id: Uuid = row.try_get("id")?;
    let password_hash: String = row.try_get("password_hash")?;
    if verify_password(password, &password_hash) {
        let authenticated_at_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| PasswordError::InvalidSystemClock)?
            .as_secs();
        let authenticated_at_unix =
            i64::try_from(authenticated_at_unix).map_err(|_| PasswordError::InvalidSystemClock)?;
        Ok(Some(VerifiedPasswordAuthentication {
            account_id,
            authenticated_at_unix,
        }))
    } else {
        Ok(None)
    }
}

/// Change a password after recent MFA reauthentication and current-password
/// verification. MFA freshness is loaded from the locked current session row;
/// callers cannot supply or forge its timestamp. The account row lock
/// serializes concurrent credential edits.
pub async fn change_password(
    pool: &PgPool,
    account_id: Uuid,
    current_password: &str,
    new_password: &str,
    current_session_id: Uuid,
) -> Result<(), PasswordError> {
    let mut transaction = pool.begin().await?;
    // Lock account -> current session -> password credential. This matches
    // session security operations and keeps MFA freshness stable through commit.
    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if active_account.is_none() {
        return Err(PasswordError::AccountUnavailable);
    }

    // The row lock prevents another request from changing the MFA freshness
    // state while the password and other sessions are updated below.
    let session_mfa_time = sqlx::query_scalar::<_, i64>(
        "SELECT FLOOR(EXTRACT(EPOCH FROM mfa_authenticated_at))::BIGINT \
         FROM account_sessions WHERE id = $1 AND account_id = $2 \
           AND revoked_at IS NULL AND access_expires_at > NOW() \
           AND refresh_expires_at > NOW() FOR UPDATE",
    )
    .bind(current_session_id)
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(PasswordError::AccountUnavailable)?;
    if !has_recent_mfa_reauthentication(session_mfa_time) {
        return Err(PasswordError::RecentMfaAuthenticationRequired);
    }

    let current_hash = sqlx::query_scalar::<_, String>(
        "SELECT password_hash FROM password_credentials WHERE account_id = $1 FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(PasswordError::AccountUnavailable)?;

    if !verify_password(current_password, &current_hash) {
        return Err(PasswordError::CurrentPasswordInvalid);
    }
    if verify_password(new_password, &current_hash) {
        return Err(PasswordError::PasswordReuse);
    }
    let new_hash = hash_password(new_password)?;

    sqlx::query(
        "UPDATE password_credentials SET password_hash = $2, password_changed_at = NOW() \
         WHERE account_id = $1",
    )
    .bind(account_id)
    .bind(new_hash.as_str())
    .execute(&mut *transaction)
    .await?;

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type) \
         VALUES ($1, $2, 'account.password.changed')",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    let revoked_sessions = sqlx::query(
        "UPDATE account_sessions SET revoked_at = NOW() \
         WHERE account_id = $1 AND id <> $2 AND revoked_at IS NULL",
    )
    .bind(account_id)
    .bind(current_session_id)
    .execute(&mut *transaction)
    .await?;

    if revoked_sessions.rows_affected() > 0 {
        sqlx::query(
            "INSERT INTO account_session_security_events (id, account_id, session_id, event_type) \
             VALUES ($1, $2, $3, 'session.revoked_others')",
        )
        .bind(Uuid::new_v4())
        .bind(account_id)
        .bind(current_session_id)
        .execute(&mut *transaction)
        .await?;
    }

    transaction.commit().await?;
    Ok(())
}

/// Hash a password using Argon2id v=19, m=19 MiB, t=2, p=1 and a random salt.
pub fn hash_password(password: &str) -> Result<Zeroizing<String>, PasswordError> {
    validate_password(password)?;

    let mut salt = Zeroizing::new([0_u8; PASSWORD_SALT_BYTES]);
    getrandom::fill(&mut *salt).map_err(|_| PasswordError::RandomFailure)?;

    let mut hash = Zeroizing::new([0_u8; PASSWORD_HASH_BYTES]);
    Argon2::default()
        .hash_password_into(password.as_bytes(), &*salt, &mut *hash)
        .map_err(|_| PasswordError::HashFailure)?;

    let salt_encoded = BASE64_NOPAD.encode(&*salt);
    let hash_encoded = BASE64_NOPAD.encode(&*hash);
    Ok(Zeroizing::new(format!(
        "{ARGON2_PHC_PREFIX}{salt_encoded}${hash_encoded}"
    )))
}

/// Verify only the exact Argon2id parameter profile emitted by this module.
/// Unknown or malformed stored formats fail closed instead of selecting
/// attacker-controlled memory/time costs from the database value.
pub fn verify_password(password: &str, encoded_hash: &str) -> bool {
    if password.is_empty() || password.len() > PASSWORD_MAX_BYTES {
        return false;
    }

    let Some((salt, expected_hash)) = parse_password_hash(encoded_hash) else {
        let _ = burn_password_verification(password);
        return false;
    };
    let mut actual_hash = Zeroizing::new([0_u8; PASSWORD_HASH_BYTES]);
    if Argon2::default()
        .hash_password_into(password.as_bytes(), &salt, &mut *actual_hash)
        .is_err()
    {
        return false;
    }

    bool::from(actual_hash.as_slice().ct_eq(expected_hash.as_slice()))
}

/// Enforce the Amethys account password policy on the server. The desktop may
/// mirror these checks for immediate feedback, but this function is authoritative.
fn validate_password(password: &str) -> Result<(), PasswordError> {
    let characters = password.chars();
    let character_count = characters.clone().count();
    let has_uppercase = characters
        .clone()
        .any(|character| character.is_ascii_uppercase());
    let has_lowercase = characters
        .clone()
        .any(|character| character.is_ascii_lowercase());
    let has_digit = characters
        .clone()
        .any(|character| character.is_ascii_digit());
    let has_symbol = characters.clone().any(|character| {
        !character.is_alphanumeric() && !character.is_whitespace() && !character.is_control()
    });

    if !(PASSWORD_MIN_CHARACTERS..=PASSWORD_MAX_CHARACTERS).contains(&character_count)
        || password.len() > PASSWORD_MAX_BYTES
        || !has_uppercase
        || !has_lowercase
        || !has_digit
        || !has_symbol
    {
        return Err(PasswordError::InvalidPassword);
    }
    Ok(())
}

fn parse_password_hash(
    encoded: &str,
) -> Option<([u8; PASSWORD_SALT_BYTES], [u8; PASSWORD_HASH_BYTES])> {
    let fields = encoded.split('$').collect::<Vec<_>>();
    if fields.len() != 6
        || !fields[0].is_empty()
        || fields[1] != "argon2id"
        || fields[2] != "v=19"
        || fields[3] != "m=19456,t=2,p=1"
    {
        return None;
    }

    let salt = BASE64_NOPAD.decode(fields[4].as_bytes()).ok()?;
    let hash = BASE64_NOPAD.decode(fields[5].as_bytes()).ok()?;
    Some((salt.try_into().ok()?, hash.try_into().ok()?))
}

fn burn_password_verification(password: &str) -> Result<(), PasswordError> {
    let mut output = Zeroizing::new([0_u8; PASSWORD_HASH_BYTES]);
    // Use fresh CSPRNG material even for the dummy derivation. A fixed salt
    // provides no security benefit and can trigger hard-coded-crypto findings.
    let mut dummy_salt = Zeroizing::new([0_u8; PASSWORD_SALT_BYTES]);
    getrandom::fill(&mut *dummy_salt).map_err(|_| PasswordError::RandomFailure)?;
    Argon2::default()
        .hash_password_into(password.as_bytes(), &*dummy_salt, &mut *output)
        .map_err(|_| PasswordError::HashFailure)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{PasswordError, hash_password, verify_password};
    use uuid::Uuid;

    #[test]
    fn hashes_and_verifies_passwords_with_random_salts() {
        let password = format!("Amethys test password {}!", Uuid::new_v4());
        let first = hash_password(&password).expect("hash password");
        let second = hash_password(&password).expect("hash password");

        assert_ne!(first.as_str(), second.as_str());
        assert!(first.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(verify_password(&password, first.as_str()));
        let different_password = format!("Amethys different password {}!", Uuid::new_v4());
        assert!(!verify_password(&different_password, first.as_str()));
    }

    #[test]
    fn enforces_eight_character_complexity_policy() {
        assert!(hash_password("Abcdef1!").is_ok());
        for invalid in [
            "Abc1!",      // too short
            "abcdefgh1!", // missing uppercase
            "ABCDEFGH1!", // missing lowercase
            "Abcdefgh!",  // missing digit
            "Abcdefgh1",  // missing symbol
            "Abc def1",   // whitespace is not a symbol
        ] {
            assert!(
                matches!(hash_password(invalid), Err(PasswordError::InvalidPassword)),
                "expected policy rejection for {invalid:?}"
            );
        }
        assert!(matches!(
            hash_password(&format!("Abcdef1!{}", "x".repeat(121))),
            Err(PasswordError::InvalidPassword)
        ));
    }

    #[test]
    fn rejects_unknown_or_malformed_hash_profiles() {
        let password = format!("Amethys malformed-hash test {}", Uuid::new_v4());
        assert!(!verify_password(&password, "not-a-phc-hash"));
        assert!(!verify_password(
            &password,
            "$argon2id$v=19$m=999999,t=99,p=99$AAAA$AAAA"
        ));
    }
}
