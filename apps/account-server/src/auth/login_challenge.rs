//! Short-lived pre-authentication challenges bridging password checks to MFA.

use data_encoding::BASE64URL_NOPAD;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    auth::{
        password::VerifiedPasswordAuthentication,
        session::{
            SessionError, SessionTokens, create_authenticated_session_in_transaction,
            create_recovery_authenticated_session_in_transaction,
        },
    },
    mfa::{
        recovery_codes::{
            RecoveryCodeError, consume_recovery_code_in_transaction, find_recovery_code_id,
        },
        secret::TotpKeyRing,
        verification::{TotpVerificationError, verify_active_totp_for_session},
    },
};

const PRE_AUTH_TOKEN_PREFIX: &str = "am_pa_";
const PRE_AUTH_RANDOM_BYTES: usize = 32;
const MAX_CHALLENGE_ATTEMPTS: i16 = 5;
const MAX_LOGIN_CHALLENGES_PER_WINDOW: i64 = 8;

#[derive(Debug, Error)]
pub enum LoginChallengeError {
    #[error("account has no active TOTP factor")]
    NoActiveTotpFactor,
    #[error("too many login challenges were created for this account")]
    RateLimited,
    #[error("recent password authentication is required")]
    RecentPasswordAuthenticationRequired,
    #[error("operating-system random generator failed")]
    RandomFailure,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("TOTP verification failed")]
    Totp(#[from] TotpVerificationError),
    #[error("recovery-code verification failed")]
    RecoveryCode(#[from] RecoveryCodeError),
    #[error("session creation failed")]
    Session(#[from] SessionError),
}

pub struct RecoveryPreAuthChallenge {
    pub challenge_id: Uuid,
    pub pre_auth_session_id: Uuid,
}

pub struct PreAuthChallenge {
    pub challenge_id: Uuid,
    pub pre_auth_session_id: Uuid,
    pub pre_auth_token: Zeroizing<String>,
    pub expires_at_unix: i64,
    pub recovery_challenge: Option<RecoveryPreAuthChallenge>,
}

/// Caller-provided proof material for one pre-authentication TOTP challenge.
pub struct TotpLoginSubmission<'a> {
    pub challenge_id: Uuid,
    pub pre_auth_session_id: Uuid,
    pub pre_auth_token: &'a str,
    pub factor_id: Uuid,
    pub submitted_code: &'a str,
    pub device_name: Option<&'a str>,
}

pub struct RecoveryLoginSubmission<'a> {
    pub challenge_id: Uuid,
    pub pre_auth_session_id: Uuid,
    pub pre_auth_token: &'a str,
    pub submitted_code: &'a str,
    pub device_name: Option<&'a str>,
}

/// Start a five-minute TOTP challenge after password verification.
///
/// The challenge can only start from a recent opaque password-verification proof.
/// The challenge secret is returned once and only its SHA-256 digest is persisted.
pub async fn begin_totp_login_challenge(
    pool: &PgPool,
    password_authentication: VerifiedPasswordAuthentication,
) -> Result<PreAuthChallenge, LoginChallengeError> {
    if !password_authentication.is_recent() {
        return Err(LoginChallengeError::RecentPasswordAuthenticationRequired);
    }
    let account_id = password_authentication.account_id;
    let challenge_id = Uuid::new_v4();
    let pre_auth_session_id = Uuid::new_v4();
    let pre_auth_token = generate_pre_auth_token()?;
    let challenge_hash = hash_pre_auth_token(pre_auth_token.as_str());

    let mut transaction = pool.begin().await?;
    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if active_account.is_none() {
        return Err(LoginChallengeError::NoActiveTotpFactor);
    }

    // Password login may be completed by a passkey or a recovery code.
    // TOTP remains accepted for existing accounts during migration, but it
    // is no longer a prerequisite for creating the password challenge.
    let has_active_factor = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM mfa_credentials \
         WHERE account_id = $1 AND status = 'active' AND kind IN ('totp', 'webauthn'))",
    )
    .bind(account_id)
    .fetch_one(&mut *transaction)
    .await?;
    let has_recovery_codes = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM mfa_recovery_codes \
         WHERE account_id = $1 AND consumed_at IS NULL)",
    )
    .bind(account_id)
    .fetch_one(&mut *transaction)
    .await?;
    if !has_active_factor && !has_recovery_codes {
        return Err(LoginChallengeError::NoActiveTotpFactor);
    }

    // The account row lock serializes this account-wide limit across server replicas.
    let recent_challenge_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM mfa_challenges \
         WHERE account_id = $1 AND purpose = 'login' AND method = 'totp' \
           AND created_at > NOW() - INTERVAL '15 minutes'",
    )
    .bind(account_id)
    .fetch_one(&mut *transaction)
    .await?;
    if recent_challenge_count >= MAX_LOGIN_CHALLENGES_PER_WINDOW {
        return Err(LoginChallengeError::RateLimited);
    }

    let expiry = sqlx::query_scalar::<_, i64>(
        "INSERT INTO mfa_challenges \
         (id, account_id, pre_auth_session_id, purpose, method, challenge_hash, expires_at) \
         VALUES ($1, $2, $3, 'login', 'totp', $4, NOW() + INTERVAL '5 minutes') \
         RETURNING FLOOR(EXTRACT(EPOCH FROM expires_at))::BIGINT",
    )
    .bind(challenge_id)
    .bind(account_id)
    .bind(pre_auth_session_id)
    .bind(challenge_hash.as_slice())
    .fetch_one(&mut *transaction)
    .await?;

    let has_recovery_codes = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM mfa_recovery_codes \
         WHERE account_id = $1 AND consumed_at IS NULL)",
    )
    .bind(account_id)
    .fetch_one(&mut *transaction)
    .await?;

    let recovery_challenge = if has_recovery_codes {
        let recovery_challenge_id = Uuid::new_v4();
        let recovery_pre_auth_session_id = pre_auth_session_id;
        sqlx::query(
            "INSERT INTO mfa_challenges \
             (id, account_id, pre_auth_session_id, purpose, method, challenge_hash, expires_at) \
             VALUES ($1, $2, $3, 'login', 'recovery', $4, NOW() + INTERVAL '5 minutes')",
        )
        .bind(recovery_challenge_id)
        .bind(account_id)
        .bind(recovery_pre_auth_session_id)
        .bind(challenge_hash.as_slice())
        .execute(&mut *transaction)
        .await?;
        Some(RecoveryPreAuthChallenge {
            challenge_id: recovery_challenge_id,
            pre_auth_session_id: recovery_pre_auth_session_id,
        })
    } else {
        None
    };

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'auth.mfa.challenge.created', \
                 jsonb_build_object('method', 'totp'))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    if recovery_challenge.is_some() {
        sqlx::query(
            "INSERT INTO security_events (id, account_id, event_type, metadata) \
             VALUES ($1, $2, 'auth.mfa.challenge.created', \
                     jsonb_build_object('method', 'recovery'))",
        )
        .bind(Uuid::new_v4())
        .bind(account_id)
        .execute(&mut *transaction)
        .await?;
    }

    transaction.commit().await?;

    Ok(PreAuthChallenge {
        challenge_id,
        pre_auth_session_id,
        pre_auth_token,
        expires_at_unix: expiry,
        recovery_challenge,
    })
}

/// Verify a recovery-code login challenge and create the session atomically.
/// The code, challenge and session are committed together; replaying either the
/// challenge or the recovery code cannot create a second authenticated session.
pub async fn verify_recovery_login_challenge(
    pool: &PgPool,
    submission: RecoveryLoginSubmission<'_>,
) -> Result<Option<SessionTokens>, LoginChallengeError> {
    let RecoveryLoginSubmission {
        challenge_id,
        pre_auth_session_id,
        pre_auth_token,
        submitted_code,
        device_name,
    } = submission;

    let Some(challenge_hash) = parse_and_hash_pre_auth_token(pre_auth_token) else {
        return Ok(None);
    };

    let account_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT account_id FROM mfa_challenges \
         WHERE id = $1 AND pre_auth_session_id = $2 AND purpose = 'login' \
           AND method = 'recovery' AND challenge_hash = $3 \
           AND consumed_at IS NULL AND expires_at > NOW() AND attempts < $4",
    )
    .bind(challenge_id)
    .bind(pre_auth_session_id)
    .bind(challenge_hash.as_slice())
    .bind(MAX_CHALLENGE_ATTEMPTS)
    .fetch_optional(pool)
    .await?;
    let Some(account_id) = account_id else {
        return Ok(None);
    };

    let recovery_code_id = find_recovery_code_id(pool, account_id, submitted_code).await?;
    let Some(recovery_code_id) = recovery_code_id else {
        let attempts = sqlx::query_scalar::<_, i16>(
            "UPDATE mfa_challenges SET attempts = attempts + 1, \
             consumed_at = CASE WHEN attempts + 1 >= $4 THEN NOW() ELSE consumed_at END \
             WHERE id = $1 AND pre_auth_session_id = $2 AND challenge_hash = $3 \
               AND purpose = 'login' AND method = 'recovery' \
               AND consumed_at IS NULL AND expires_at > NOW() AND attempts < $4 \
             RETURNING attempts",
        )
        .bind(challenge_id)
        .bind(pre_auth_session_id)
        .bind(challenge_hash.as_slice())
        .bind(MAX_CHALLENGE_ATTEMPTS)
        .fetch_optional(pool)
        .await?;

        if attempts == Some(MAX_CHALLENGE_ATTEMPTS) {
            sqlx::query(
                "INSERT INTO security_events (id, account_id, event_type, metadata) \
                 VALUES ($1, $2, 'auth.mfa.challenge.exhausted', \
                         jsonb_build_object('method', 'recovery'))",
            )
            .bind(Uuid::new_v4())
            .bind(account_id)
            .execute(pool)
            .await?;
        }
        return Ok(None);
    };

    let mut transaction = pool.begin().await?;
    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if active_account.is_none() {
        transaction.rollback().await?;
        return Ok(None);
    }

    let consumed_challenge = sqlx::query_scalar::<_, Uuid>(
        "UPDATE mfa_challenges SET consumed_at = NOW() \
         WHERE id = $1 AND account_id = $2 AND pre_auth_session_id = $3 \
           AND purpose = 'login' AND method = 'recovery' AND challenge_hash = $4 \
           AND consumed_at IS NULL AND expires_at > NOW() AND attempts < $5 \
         RETURNING account_id",
    )
    .bind(challenge_id)
    .bind(account_id)
    .bind(pre_auth_session_id)
    .bind(challenge_hash.as_slice())
    .bind(MAX_CHALLENGE_ATTEMPTS)
    .fetch_optional(&mut *transaction)
    .await?;
    if consumed_challenge.is_none() {
        transaction.rollback().await?;
        return Ok(None);
    }

    if !consume_recovery_code_in_transaction(&mut transaction, account_id, recovery_code_id).await?
    {
        transaction.rollback().await?;
        return Ok(None);
    }

    // TOTP and recovery are alternate methods for one password proof. Once
    // either succeeds, invalidate every sibling challenge from that proof.
    sqlx::query(
        "UPDATE mfa_challenges SET consumed_at = NOW() \
         WHERE account_id = $1 AND pre_auth_session_id = $2 \
           AND purpose = 'login' AND consumed_at IS NULL",
    )
    .bind(account_id)
    .bind(pre_auth_session_id)
    .execute(&mut *transaction)
    .await?;

    let session = create_recovery_authenticated_session_in_transaction(
        &mut transaction,
        account_id,
        device_name,
    )
    .await?;
    transaction.commit().await?;
    Ok(Some(session))
}

/// Verify one TOTP challenge and create a fully authenticated session.
///
/// A challenge is consumed once only after the TOTP code has been accepted.
/// Five failed submissions exhaust that individual challenge, not the
/// account's registered MFA factor.
pub async fn verify_totp_login_challenge(
    pool: &PgPool,
    key_ring: &TotpKeyRing,
    submission: TotpLoginSubmission<'_>,
) -> Result<Option<SessionTokens>, LoginChallengeError> {
    let TotpLoginSubmission {
        challenge_id,
        pre_auth_session_id,
        pre_auth_token,
        factor_id,
        submitted_code,
        device_name,
    } = submission;

    let Some(challenge_hash) = parse_and_hash_pre_auth_token(pre_auth_token) else {
        return Ok(None);
    };

    let account_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT account_id FROM mfa_challenges \
         WHERE id = $1 AND pre_auth_session_id = $2 AND purpose = 'login' AND method = 'totp' \
           AND challenge_hash = $3 AND consumed_at IS NULL AND expires_at > NOW() AND attempts < $4",
    )
    .bind(challenge_id)
    .bind(pre_auth_session_id)
    .bind(challenge_hash.as_slice())
    .bind(MAX_CHALLENGE_ATTEMPTS)
    .fetch_optional(pool)
    .await?;
    let Some(account_id) = account_id else {
        return Ok(None);
    };

    let verified_totp =
        verify_active_totp_for_session(pool, key_ring, account_id, factor_id, submitted_code)
            .await?;
    let Some(verified_totp) = verified_totp else {
        let attempts = sqlx::query_scalar::<_, i16>(
            "UPDATE mfa_challenges SET attempts = attempts + 1, \
             consumed_at = CASE WHEN attempts + 1 >= $4 THEN NOW() ELSE consumed_at END \
             WHERE id = $1 AND pre_auth_session_id = $2 AND challenge_hash = $3 \
               AND consumed_at IS NULL AND expires_at > NOW() AND attempts < $4 \
             RETURNING attempts",
        )
        .bind(challenge_id)
        .bind(pre_auth_session_id)
        .bind(challenge_hash.as_slice())
        .bind(MAX_CHALLENGE_ATTEMPTS)
        .fetch_optional(pool)
        .await?;

        if attempts == Some(MAX_CHALLENGE_ATTEMPTS) {
            sqlx::query(
                "INSERT INTO security_events (id, account_id, event_type, metadata) \
                 VALUES ($1, $2, 'auth.mfa.challenge.exhausted', \
                         jsonb_build_object('method', 'totp'))",
            )
            .bind(Uuid::new_v4())
            .bind(account_id)
            .execute(pool)
            .await?;
        }
        return Ok(None);
    };

    let mut transaction = pool.begin().await?;
    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if active_account.is_none() {
        transaction.rollback().await?;
        return Ok(None);
    }

    let consumed = sqlx::query_scalar::<_, Uuid>(
        "UPDATE mfa_challenges SET consumed_at = NOW() \
         WHERE id = $1 AND pre_auth_session_id = $2 AND challenge_hash = $3 \
           AND consumed_at IS NULL AND expires_at > NOW() AND attempts < $4 \
         RETURNING account_id",
    )
    .bind(challenge_id)
    .bind(pre_auth_session_id)
    .bind(challenge_hash.as_slice())
    .bind(MAX_CHALLENGE_ATTEMPTS)
    .fetch_optional(&mut *transaction)
    .await?;
    if consumed.is_none() {
        transaction.rollback().await?;
        return Ok(None);
    }

    // A successful TOTP proof also invalidates the sibling recovery challenge.
    sqlx::query(
        "UPDATE mfa_challenges SET consumed_at = NOW() \
         WHERE account_id = $1 AND pre_auth_session_id = $2 \
           AND purpose = 'login' AND consumed_at IS NULL",
    )
    .bind(account_id)
    .bind(pre_auth_session_id)
    .execute(&mut *transaction)
    .await?;

    let session =
        create_authenticated_session_in_transaction(&mut transaction, verified_totp, device_name)
            .await?;
    transaction.commit().await?;

    Ok(Some(session))
}

fn generate_pre_auth_token() -> Result<Zeroizing<String>, LoginChallengeError> {
    let mut random = Zeroizing::new([0_u8; PRE_AUTH_RANDOM_BYTES]);
    getrandom::fill(&mut *random).map_err(|_| LoginChallengeError::RandomFailure)?;

    let encoded = BASE64URL_NOPAD.encode(&*random);
    let mut token = Zeroizing::new(String::with_capacity(
        PRE_AUTH_TOKEN_PREFIX.len() + encoded.len(),
    ));
    token.push_str(PRE_AUTH_TOKEN_PREFIX);
    token.push_str(&encoded);
    Ok(token)
}

fn parse_and_hash_pre_auth_token(token: &str) -> Option<[u8; 32]> {
    let encoded = token.strip_prefix(PRE_AUTH_TOKEN_PREFIX)?;
    if encoded.len() != 43
        || !encoded
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return None;
    }
    Some(hash_pre_auth_token(token))
}

fn hash_pre_auth_token(token: &str) -> [u8; 32] {
    // SHA-256 is appropriate here because the pre-auth token contains 256 bits of CSPRNG entropy; this is not password hashing.
    Sha256::digest(token.as_bytes()).into()
}

/// A non-secret factor description shown after successful password verification.
#[derive(Debug, Clone)]
pub struct LoginTotpFactor {
    pub id: Uuid,
    pub display_name: String,
}

/// List active TOTP factors only when the caller presents the exact live
/// pre-authentication challenge and its bearer secret.
pub async fn list_login_totp_factors(
    pool: &PgPool,
    challenge_id: Uuid,
    pre_auth_session_id: Uuid,
    pre_auth_token: &str,
) -> Result<Vec<LoginTotpFactor>, LoginChallengeError> {
    let Some(challenge_hash) = parse_and_hash_pre_auth_token(pre_auth_token) else {
        return Ok(Vec::new());
    };

    let factors = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT m.id, m.display_name \
         FROM mfa_credentials AS m \
         INNER JOIN mfa_challenges AS c ON c.account_id = m.account_id \
         WHERE c.id = $1 AND c.pre_auth_session_id = $2 AND c.purpose = 'login' \
           AND c.method = 'totp' AND c.challenge_hash = $3 \
           AND c.consumed_at IS NULL AND c.expires_at > NOW() \
           AND m.kind = 'totp' AND m.status = 'active' \
         ORDER BY m.created_at, m.id",
    )
    .bind(challenge_id)
    .bind(pre_auth_session_id)
    .bind(challenge_hash.as_slice())
    .fetch_all(pool)
    .await?;

    Ok(factors
        .into_iter()
        .map(|(id, display_name)| LoginTotpFactor { id, display_name })
        .collect())
}
