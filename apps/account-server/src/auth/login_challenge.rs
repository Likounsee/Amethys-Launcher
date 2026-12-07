//! Short-lived pre-authentication challenges bridging password checks to MFA.

use std::time::{SystemTime, UNIX_EPOCH};

use data_encoding::BASE64URL_NOPAD;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    auth::session::{SessionError, SessionTokens, create_authenticated_session_in_transaction},
    mfa::{
        secret::TotpKeyRing,
        verification::{TotpVerificationError, verify_active_totp},
    },
};

const PRE_AUTH_TOKEN_PREFIX: &str = "am_pa_";
const PRE_AUTH_RANDOM_BYTES: usize = 32;
const MAX_CHALLENGE_ATTEMPTS: i16 = 5;

#[derive(Debug, Error)]
pub enum LoginChallengeError {
    #[error("account has no active TOTP factor")]
    NoActiveTotpFactor,
    #[error("operating-system random generator failed")]
    RandomFailure,
    #[error("system clock is before the Unix epoch")]
    InvalidSystemClock,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("TOTP verification failed")]
    Totp(#[from] TotpVerificationError),
    #[error("session creation failed")]
    Session(#[from] SessionError),
}

pub struct PreAuthChallenge {
    pub challenge_id: Uuid,
    pub pre_auth_session_id: Uuid,
    pub pre_auth_token: Zeroizing<String>,
    pub expires_at_unix: i64,
}

/// Caller-provided proof material for one pre-authentication TOTP challenge.
pub struct TotpLoginSubmission<'a> {
    pub account_id: Uuid,
    pub challenge_id: Uuid,
    pub pre_auth_session_id: Uuid,
    pub pre_auth_token: &'a str,
    pub factor_id: Uuid,
    pub submitted_code: &'a str,
    pub device_name: Option<&'a str>,
}

/// Start a five-minute TOTP challenge after password verification.
///
/// The caller must only supply an account ID returned by a successful
/// password check. The challenge secret is returned once and only its SHA-256
/// digest is persisted.
pub async fn begin_totp_login_challenge(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<PreAuthChallenge, LoginChallengeError> {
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

    let has_active_totp = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM mfa_credentials \
         WHERE account_id = $1 AND kind = 'totp' AND status = 'active')",
    )
    .bind(account_id)
    .fetch_one(&mut *transaction)
    .await?;
    if !has_active_totp {
        return Err(LoginChallengeError::NoActiveTotpFactor);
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

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'auth.mfa.challenge.created', \
                 jsonb_build_object('method', 'totp'))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;

    Ok(PreAuthChallenge {
        challenge_id,
        pre_auth_session_id,
        pre_auth_token,
        expires_at_unix: expiry,
    })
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
        account_id,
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

    let challenge_exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM mfa_challenges \
         WHERE id = $1 AND account_id = $2 AND pre_auth_session_id = $3 \
           AND purpose = 'login' AND method = 'totp' AND challenge_hash = $4 \
           AND consumed_at IS NULL AND expires_at > NOW() AND attempts < $5)",
    )
    .bind(challenge_id)
    .bind(account_id)
    .bind(pre_auth_session_id)
    .bind(challenge_hash.as_slice())
    .bind(MAX_CHALLENGE_ATTEMPTS)
    .fetch_one(pool)
    .await?;
    if !challenge_exists {
        return Ok(None);
    }

    let code_is_valid =
        verify_active_totp(pool, key_ring, account_id, factor_id, submitted_code).await?;
    if !code_is_valid {
        let attempts = sqlx::query_scalar::<_, i16>(
            "UPDATE mfa_challenges SET attempts = attempts + 1, \
             consumed_at = CASE WHEN attempts + 1 >= $5 THEN NOW() ELSE consumed_at END \
             WHERE id = $1 AND account_id = $2 AND pre_auth_session_id = $3 \
               AND challenge_hash = $4 AND consumed_at IS NULL AND expires_at > NOW() \
               AND attempts < $5 \
             RETURNING attempts",
        )
        .bind(challenge_id)
        .bind(account_id)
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
    }

    let mut transaction = pool.begin().await?;
    let consumed = sqlx::query_scalar::<_, Uuid>(
        "UPDATE mfa_challenges SET consumed_at = NOW() \
         WHERE id = $1 AND account_id = $2 AND pre_auth_session_id = $3 \
           AND challenge_hash = $4 AND consumed_at IS NULL AND expires_at > NOW() \
           AND attempts < $5 \
         RETURNING account_id",
    )
    .bind(challenge_id)
    .bind(account_id)
    .bind(pre_auth_session_id)
    .bind(challenge_hash.as_slice())
    .bind(MAX_CHALLENGE_ATTEMPTS)
    .fetch_optional(&mut *transaction)
    .await?;
    if consumed.is_none() {
        transaction.rollback().await?;
        return Ok(None);
    }

    let authenticated_at = unix_now()?;
    let session = create_authenticated_session_in_transaction(
        &mut transaction,
        account_id,
        factor_id,
        authenticated_at,
        device_name,
    )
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
    Sha256::digest(token.as_bytes()).into()
}

fn unix_now() -> Result<i64, LoginChallengeError> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| LoginChallengeError::InvalidSystemClock)?
        .as_secs();
    i64::try_from(seconds).map_err(|_| LoginChallengeError::InvalidSystemClock)
}
