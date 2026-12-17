//! WebAuthn passkey registration and password-plus-passkey authentication.
//!
//! Ceremony state is persisted server-side in PostgreSQL and consumed once.
//! The webauthn-rs serialization feature is intentionally used only for this
//! private database state, never for client-controlled cookies or tokens.
use data_encoding::BASE64URL_NOPAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use thiserror::Error;
use uuid::Uuid;
use webauthn_rs::prelude::{
    CreationChallengeResponse, Passkey, PasskeyAuthentication, PasskeyRegistration,
    PublicKeyCredential, RegisterPublicKeyCredential, RequestChallengeResponse, Webauthn,
};
use zeroize::Zeroizing;

use crate::{
    auth::session::{
        SessionError, SessionTokens, create_factor_authenticated_session_in_transaction,
    },
    mfa::{
        has_recent_mfa_reauthentication,
        recovery_codes::{self, RecoveryCodeError},
    },
};

const CEREMONY_LIFETIME_MINUTES: i32 = 5;
const MAX_CEREMONY_ATTEMPTS: i16 = 5;
const MAX_PENDING_REGISTRATION_CHALLENGES: i64 = 3;
const MAX_PENDING_LOGIN_CHALLENGES: i64 = 5;
const LOGIN_TOKEN_PREFIX: &str = "am_pa_";
const LOGIN_TOKEN_BYTES: usize = 32;
const ONBOARDING_TOKEN_PREFIX: &str = "am_on_";

#[derive(Debug, Error)]
pub enum PasskeyError {
    #[error("recent MFA authentication is required")]
    RecentMfaRequired,
    #[error("account or session is unavailable")]
    Unavailable,
    #[error("passkey ceremony is invalid or expired")]
    InvalidCeremony,
    #[error("passkey is invalid")]
    InvalidPasskey,
    #[error("the last active MFA factor cannot be revoked")]
    LastActiveFactorRequired,
    #[error("too many pending passkey ceremonies")]
    TooManyPendingCeremonies,
    #[error("passkey already exists")]
    DuplicateCredential,
    #[error("operating-system random generator failed")]
    RandomFailure,
    #[error("passkey ceremony serialization failed")]
    Serialization,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("session creation failed")]
    Session(#[from] SessionError),
    #[error("recovery-code generation failed")]
    Recovery(#[from] RecoveryCodeError),
}

#[derive(Debug, Serialize)]
pub struct PasskeyEnrollmentStart {
    pub challenge_id: Uuid,
    pub options: CreationChallengeResponse,
    pub expires_at_unix: i64,
}

#[derive(Debug, Serialize)]
pub struct PasskeyLoginStart {
    pub challenge_id: Uuid,
    pub options: RequestChallengeResponse,
    pub expires_at_unix: i64,
}

#[derive(Deserialize)]
pub struct PasskeyEnrollmentFinish {
    pub challenge_id: Uuid,
    pub credential: RegisterPublicKeyCredential,
}

#[derive(Deserialize)]
pub struct PasskeyLoginFinish {
    pub challenge_id: Uuid,
    pub pre_auth_session_id: Uuid,
    pub pre_auth_token: String,
    pub credential: PublicKeyCredential,
    pub device_name: Option<String>,
}

impl Drop for PasskeyLoginFinish {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.pre_auth_token.zeroize();
    }
}

#[derive(Debug, Serialize)]
pub struct PasskeyFactor {
    pub id: Uuid,
    pub display_name: String,
    pub created_at_unix: i64,
}

#[derive(Serialize, Deserialize)]
struct StoredRegistration {
    state: PasskeyRegistration,
    display_name: String,
}

#[derive(Serialize, Deserialize)]
struct StoredAuthentication {
    state: PasskeyAuthentication,
}

async fn clear_expired_ceremony_state(pool: &PgPool) -> Result<(), PasskeyError> {
    sqlx::query(
        "UPDATE mfa_challenges SET challenge_state = NULL \
         WHERE id IN (
             SELECT id FROM mfa_challenges
             WHERE method = 'webauthn' AND challenge_state IS NOT NULL
               AND (consumed_at IS NOT NULL OR expires_at <= NOW())
             ORDER BY created_at LIMIT 1000
         )",
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct InitialPasskeyEnrollmentStart {
    pub challenge_id: Uuid,
    pub options: CreationChallengeResponse,
    pub expires_at_unix: i64,
}

#[derive(Deserialize)]
pub struct InitialPasskeyEnrollmentFinish {
    pub challenge_id: Uuid,
    pub credential: RegisterPublicKeyCredential,
}

pub struct InitialPasskeyEnrollmentComplete {
    pub credential_id: Uuid,
    pub recovery_codes: Vec<Zeroizing<String>>,
}

/// Start the first-factor passkey ceremony using the one-time email-verification proof.
pub async fn begin_initial_enrollment(
    pool: &PgPool,
    webauthn: &Webauthn,
    onboarding_token: &str,
    display_name: &str,
) -> Result<InitialPasskeyEnrollmentStart, PasskeyError> {
    let token_hash =
        parse_onboarding_token(onboarding_token).ok_or(PasskeyError::InvalidCeremony)?;
    let display_name = validate_display_name(display_name)?.to_owned();
    clear_expired_ceremony_state(pool).await?;
    let mut tx = pool.begin().await?;
    let row = sqlx::query(
        "SELECT a.id, a.email_normalized, a.display_name
         FROM account_onboarding_tokens o
         INNER JOIN accounts a ON a.id = o.account_id
         WHERE o.token_hash = $1 AND o.consumed_at IS NULL AND o.expires_at > NOW()
           AND a.status = 'pending' AND a.email_verified_at IS NOT NULL
         FOR UPDATE OF a, o",
    )
    .bind(token_hash.as_slice())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(PasskeyError::InvalidCeremony)?;
    let account_id: Uuid = row.try_get("id")?;
    let email: String = row.try_get("email_normalized")?;
    let account_name: Option<String> = row.try_get("display_name")?;
    let (options, state) = webauthn
        .start_passkey_registration(
            account_id,
            &email,
            account_name.as_deref().unwrap_or(&email),
            None,
        )
        .map_err(|_| PasskeyError::InvalidPasskey)?;
    let state = serde_json::to_value(StoredRegistration {
        state,
        display_name,
    })
    .map_err(|_| PasskeyError::Serialization)?;
    let mut random = Zeroizing::new([0_u8; LOGIN_TOKEN_BYTES]);
    getrandom::fill(&mut *random).map_err(|_| PasskeyError::RandomFailure)?;
    let challenge_hash: [u8; 32] = Sha256::digest(*random).into();
    let pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM mfa_challenges WHERE account_id = $1
         AND purpose = 'webauthn_registration' AND method = 'webauthn'
         AND consumed_at IS NULL AND expires_at > NOW()",
    )
    .bind(account_id)
    .fetch_one(&mut *tx)
    .await?;
    if pending >= MAX_PENDING_REGISTRATION_CHALLENGES {
        return Err(PasskeyError::TooManyPendingCeremonies);
    }
    let challenge_id = Uuid::new_v4();
    let expires_at_unix = sqlx::query_scalar::<_, i64>(
        "INSERT INTO mfa_challenges
         (id, account_id, purpose, method, challenge_hash, challenge_state, expires_at)
         VALUES ($1, $2, 'webauthn_registration', 'webauthn', $3, $4,
                 NOW() + make_interval(mins => $5))
         RETURNING FLOOR(EXTRACT(EPOCH FROM expires_at))::BIGINT",
    )
    .bind(challenge_id)
    .bind(account_id)
    .bind(challenge_hash.as_slice())
    .bind(state)
    .bind(CEREMONY_LIFETIME_MINUTES)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(InitialPasskeyEnrollmentStart {
        challenge_id,
        options,
        expires_at_unix,
    })
}

/// Verify the first passkey, activate the account and persist ten hashed recovery
/// codes in one transaction. Plaintext codes are returned once to the browser.
pub async fn finish_initial_enrollment(
    pool: &PgPool,
    webauthn: &Webauthn,
    onboarding_token: &str,
    submission: InitialPasskeyEnrollmentFinish,
) -> Result<InitialPasskeyEnrollmentComplete, PasskeyError> {
    let token_hash =
        parse_onboarding_token(onboarding_token).ok_or(PasskeyError::InvalidCeremony)?;
    let mut tx = pool.begin().await?;
    let account_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT a.id FROM account_onboarding_tokens o
         INNER JOIN accounts a ON a.id = o.account_id
         WHERE o.token_hash = $1 AND o.consumed_at IS NULL AND o.expires_at > NOW()
           AND a.status = 'pending' AND a.email_verified_at IS NOT NULL
         FOR UPDATE OF a, o",
    )
    .bind(token_hash.as_slice())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(PasskeyError::InvalidCeremony)?;
    let row = sqlx::query(
        "SELECT challenge_state FROM mfa_challenges
         WHERE id = $1 AND account_id = $2 AND purpose = 'webauthn_registration'
           AND method = 'webauthn' AND consumed_at IS NULL AND expires_at > NOW()
           AND attempts < $3 FOR UPDATE",
    )
    .bind(submission.challenge_id)
    .bind(account_id)
    .bind(MAX_CEREMONY_ATTEMPTS)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(PasskeyError::InvalidCeremony)?;
    let state_value: serde_json::Value = row.try_get("challenge_state")?;
    let stored: StoredRegistration =
        serde_json::from_value(state_value).map_err(|_| PasskeyError::Serialization)?;
    let passkey = webauthn
        .finish_passkey_registration(&submission.credential, &stored.state)
        .map_err(|_| PasskeyError::InvalidPasskey)?;
    let credential_id = passkey.cred_id().as_ref().to_vec();
    let public_key = serde_json::to_vec(&passkey).map_err(|_| PasskeyError::Serialization)?;
    let factor_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO mfa_credentials (id, account_id, kind, display_name, status, verified_at)
         VALUES ($1, $2, 'webauthn', $3, 'active', NOW())",
    )
    .bind(factor_id)
    .bind(account_id)
    .bind(validate_display_name(&stored.display_name)?)
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        if is_unique_violation(&error) {
            PasskeyError::DuplicateCredential
        } else {
            PasskeyError::Database(error)
        }
    })?;
    sqlx::query(
        "INSERT INTO webauthn_credentials (mfa_credential_id, credential_id, public_key, sign_count)
         VALUES ($1, $2, $3, 0)",
    )
    .bind(factor_id)
    .bind(credential_id.as_slice())
    .bind(public_key)
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        if is_unique_violation(&error) {
            PasskeyError::DuplicateCredential
        } else {
            PasskeyError::Database(error)
        }
    })?;
    let activated = sqlx::query(
        "UPDATE accounts SET status = 'active', updated_at = NOW()
         WHERE id = $1 AND status = 'pending' AND email_verified_at IS NOT NULL",
    )
    .bind(account_id)
    .execute(&mut *tx)
    .await?;
    if activated.rows_affected() != 1 {
        return Err(PasskeyError::InvalidCeremony);
    }
    let consumed = sqlx::query(
        "UPDATE account_onboarding_tokens SET consumed_at = NOW()
         WHERE token_hash = $1 AND account_id = $2 AND consumed_at IS NULL AND expires_at > NOW()",
    )
    .bind(token_hash.as_slice())
    .bind(account_id)
    .execute(&mut *tx)
    .await?;
    if consumed.rows_affected() != 1 {
        return Err(PasskeyError::InvalidCeremony);
    }
    sqlx::query(
        "UPDATE mfa_challenges SET consumed_at = NOW(), challenge_state = NULL
         WHERE id = $1 AND account_id = $2 AND consumed_at IS NULL",
    )
    .bind(submission.challenge_id)
    .bind(account_id)
    .execute(&mut *tx)
    .await?;
    let material = recovery_codes::generate_recovery_code_material()?;
    recovery_codes::persist_recovery_code_set(&mut tx, account_id, material.stored_hashes).await?;
    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata)
         VALUES ($1, $2, 'account.initial_mfa.activated',
                 jsonb_build_object('factor_id', $3::TEXT, 'method', 'webauthn'))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(factor_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(InitialPasskeyEnrollmentComplete {
        credential_id: factor_id,
        recovery_codes: material.codes,
    })
}

fn parse_onboarding_token(token: &str) -> Option<[u8; 32]> {
    let encoded = token.strip_prefix(ONBOARDING_TOKEN_PREFIX)?;
    let decoded = BASE64URL_NOPAD.decode(encoded.as_bytes()).ok()?;
    let _: [u8; LOGIN_TOKEN_BYTES] = decoded.try_into().ok()?;
    Some(Sha256::digest(token.as_bytes()).into())
}

/// Start a registration ceremony after a recent MFA-authenticated session.
pub async fn begin_enrollment(
    pool: &PgPool,
    webauthn: &Webauthn,
    account_id: Uuid,
    session_id: Uuid,
    mfa_authenticated_at_unix: i64,
    display_name: &str,
) -> Result<PasskeyEnrollmentStart, PasskeyError> {
    if !has_recent_mfa_reauthentication(mfa_authenticated_at_unix) {
        return Err(PasskeyError::RecentMfaRequired);
    }
    let display_name = validate_display_name(display_name)?.to_owned();
    clear_expired_ceremony_state(pool).await?;
    let (email, account_display_name) = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT email_normalized, display_name FROM accounts \
         WHERE id = $1 AND status = 'active' AND email_verified_at IS NOT NULL",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?
    .ok_or(PasskeyError::Unavailable)?;
    let existing = load_passkeys(pool, account_id).await?;
    let excluded = existing
        .iter()
        .map(|(_, passkey)| passkey.cred_id().clone())
        .collect();
    let friendly_name = account_display_name.unwrap_or(email.clone());
    let (options, state) = webauthn
        .start_passkey_registration(account_id, &email, &friendly_name, Some(excluded))
        .map_err(|_| PasskeyError::InvalidPasskey)?;

    let challenge_id = Uuid::new_v4();
    let state = serde_json::to_value(StoredRegistration {
        state,
        display_name,
    })
    .map_err(|_| PasskeyError::Serialization)?;
    let mut random = Zeroizing::new([0_u8; LOGIN_TOKEN_BYTES]);
    getrandom::fill(&mut *random).map_err(|_| PasskeyError::RandomFailure)?;
    let challenge_hash: [u8; 32] = Sha256::digest(*random).into();
    let mut tx = pool.begin().await?;
    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    if active_account.is_none() {
        return Err(PasskeyError::Unavailable);
    }
    let live_session = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM account_sessions WHERE id = $1 AND account_id = $2 \
         AND revoked_at IS NULL AND access_expires_at > NOW() AND refresh_expires_at > NOW() \
         FOR UPDATE",
    )
    .bind(session_id)
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    if live_session.is_none() {
        return Err(PasskeyError::Unavailable);
    }
    let pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM mfa_challenges WHERE account_id = $1 \
         AND purpose = 'webauthn_registration' AND method = 'webauthn' \
         AND consumed_at IS NULL AND expires_at > NOW()",
    )
    .bind(account_id)
    .fetch_one(&mut *tx)
    .await?;
    if pending >= MAX_PENDING_REGISTRATION_CHALLENGES {
        return Err(PasskeyError::TooManyPendingCeremonies);
    }
    let expires_at_unix = sqlx::query_scalar::<_, i64>(
        "INSERT INTO mfa_challenges \
         (id, account_id, purpose, method, challenge_hash, challenge_state, expires_at) \
         VALUES ($1, $2, 'webauthn_registration', 'webauthn', $3, $4, \
                 NOW() + make_interval(mins => $5)) \
         RETURNING FLOOR(EXTRACT(EPOCH FROM expires_at))::BIGINT",
    )
    .bind(challenge_id)
    .bind(account_id)
    .bind(challenge_hash.as_slice())
    .bind(state)
    .bind(CEREMONY_LIFETIME_MINUTES)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(PasskeyEnrollmentStart {
        challenge_id,
        options,
        expires_at_unix,
    })
}

/// Complete and atomically persist a verified passkey.
pub async fn finish_enrollment(
    pool: &PgPool,
    webauthn: &Webauthn,
    account_id: Uuid,
    session_id: Uuid,
    mfa_authenticated_at_unix: i64,
    submission: PasskeyEnrollmentFinish,
) -> Result<Uuid, PasskeyError> {
    if !has_recent_mfa_reauthentication(mfa_authenticated_at_unix) {
        return Err(PasskeyError::RecentMfaRequired);
    }
    let mut tx = pool.begin().await?;
    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    if active_account.is_none() {
        return Err(PasskeyError::Unavailable);
    }
    let row = sqlx::query(
        "SELECT challenge_state FROM mfa_challenges \
         WHERE id = $1 AND account_id = $2 AND purpose = 'webauthn_registration' \
           AND method = 'webauthn' AND consumed_at IS NULL AND expires_at > NOW() \
           AND attempts < $3 FOR UPDATE",
    )
    .bind(submission.challenge_id)
    .bind(account_id)
    .bind(MAX_CEREMONY_ATTEMPTS)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(PasskeyError::InvalidCeremony)?;
    let state_value: serde_json::Value = row.try_get("challenge_state")?;
    let stored: StoredRegistration =
        serde_json::from_value(state_value).map_err(|_| PasskeyError::Serialization)?;
    let display_name = validate_display_name(&stored.display_name)?.to_owned();
    let passkey = match webauthn.finish_passkey_registration(&submission.credential, &stored.state)
    {
        Ok(passkey) => passkey,
        Err(_) => {
            sqlx::query(
                "UPDATE mfa_challenges SET attempts = attempts + 1, \
                 consumed_at = CASE WHEN attempts + 1 >= $2 THEN NOW() ELSE consumed_at END, \
                 challenge_state = CASE WHEN attempts + 1 >= $2 THEN NULL ELSE challenge_state END \
                 WHERE id = $1 AND consumed_at IS NULL",
            )
            .bind(submission.challenge_id)
            .bind(MAX_CEREMONY_ATTEMPTS)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Err(PasskeyError::InvalidPasskey);
        }
    };

    let session_is_live = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM account_sessions \
         WHERE id = $1 AND account_id = $2 AND revoked_at IS NULL \
           AND access_expires_at > NOW() AND refresh_expires_at > NOW())",
    )
    .bind(session_id)
    .bind(account_id)
    .fetch_one(&mut *tx)
    .await?;
    if !session_is_live {
        return Err(PasskeyError::Unavailable);
    }

    let credential_id = passkey.cred_id().as_ref().to_vec();
    let public_key = serde_json::to_vec(&passkey).map_err(|_| PasskeyError::Serialization)?;
    let factor_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO mfa_credentials \
         (id, account_id, kind, display_name, status, verified_at) \
         VALUES ($1, $2, 'webauthn', $3, 'active', NOW())",
    )
    .bind(factor_id)
    .bind(account_id)
    .bind(display_name)
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        if is_unique_violation(&error) {
            PasskeyError::DuplicateCredential
        } else {
            PasskeyError::Database(error)
        }
    })?;
    sqlx::query(
        "INSERT INTO webauthn_credentials \
         (mfa_credential_id, credential_id, public_key, sign_count) \
         VALUES ($1, $2, $3, 0)",
    )
    .bind(factor_id)
    .bind(credential_id.as_slice())
    .bind(public_key)
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        if is_unique_violation(&error) {
            PasskeyError::DuplicateCredential
        } else {
            PasskeyError::Database(error)
        }
    })?;

    let consumed = sqlx::query(
        "UPDATE mfa_challenges SET consumed_at = NOW(), challenge_state = NULL \
         WHERE id = $1 AND account_id = $2 AND consumed_at IS NULL",
    )
    .bind(submission.challenge_id)
    .bind(account_id)
    .execute(&mut *tx)
    .await?;
    if consumed.rows_affected() != 1 {
        return Err(PasskeyError::InvalidCeremony);
    }
    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'auth.passkey.enrolled', jsonb_build_object('factor_id', $3))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(factor_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(factor_id)
}

/// Start a passkey assertion bound to an existing, live password challenge.
pub async fn begin_login(
    pool: &PgPool,
    webauthn: &Webauthn,
    challenge_id: Uuid,
    pre_auth_session_id: Uuid,
    pre_auth_token: &str,
) -> Result<Option<PasskeyLoginStart>, PasskeyError> {
    let Some(token_hash) = parse_pre_auth_token(pre_auth_token) else {
        return Ok(None);
    };
    clear_expired_ceremony_state(pool).await?;
    let account_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT account_id FROM mfa_challenges \
         WHERE id = $1 AND pre_auth_session_id = $2 AND purpose = 'login' \
           AND method = 'totp' AND challenge_hash = $3 AND consumed_at IS NULL \
           AND expires_at > NOW() AND attempts < $4",
    )
    .bind(challenge_id)
    .bind(pre_auth_session_id)
    .bind(token_hash.as_slice())
    .bind(MAX_CEREMONY_ATTEMPTS)
    .fetch_optional(pool)
    .await?;
    let Some(account_id) = account_id else {
        return Ok(None);
    };
    let passkeys = load_passkeys(pool, account_id).await?;
    if passkeys.is_empty() {
        return Ok(None);
    }
    let only_passkeys: Vec<Passkey> = passkeys.into_iter().map(|(_, passkey)| passkey).collect();
    let (options, state) = webauthn
        .start_passkey_authentication(&only_passkeys)
        .map_err(|_| PasskeyError::InvalidPasskey)?;
    let state = serde_json::to_value(StoredAuthentication { state })
        .map_err(|_| PasskeyError::Serialization)?;
    let webauthn_challenge_id = Uuid::new_v4();
    let mut tx = pool.begin().await?;
    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    if active_account.is_none() {
        tx.rollback().await?;
        return Ok(None);
    }
    let password_challenge = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM mfa_challenges \
         WHERE id = $1 AND account_id = $2 AND pre_auth_session_id = $3 \
           AND purpose = 'login' AND method = 'totp' AND challenge_hash = $4 \
           AND consumed_at IS NULL AND expires_at > NOW() AND attempts < $5 FOR UPDATE",
    )
    .bind(challenge_id)
    .bind(account_id)
    .bind(pre_auth_session_id)
    .bind(token_hash.as_slice())
    .bind(MAX_CEREMONY_ATTEMPTS)
    .fetch_optional(&mut *tx)
    .await?;
    if password_challenge.is_none() {
        tx.rollback().await?;
        return Ok(None);
    }
    let pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM mfa_challenges WHERE account_id = $1 \
         AND pre_auth_session_id = $2 AND purpose = 'login' AND method = 'webauthn' \
         AND consumed_at IS NULL AND expires_at > NOW()",
    )
    .bind(account_id)
    .bind(pre_auth_session_id)
    .fetch_one(&mut *tx)
    .await?;
    if pending >= MAX_PENDING_LOGIN_CHALLENGES {
        tx.rollback().await?;
        return Err(PasskeyError::TooManyPendingCeremonies);
    }
    let expires_at_unix = sqlx::query_scalar::<_, i64>(
        "INSERT INTO mfa_challenges \
         (id, account_id, pre_auth_session_id, purpose, method, challenge_hash, challenge_state, expires_at) \
         VALUES ($1, $2, $3, 'login', 'webauthn', $4, $5, \
                 NOW() + make_interval(mins => $6)) \
         RETURNING FLOOR(EXTRACT(EPOCH FROM expires_at))::BIGINT",
    )
    .bind(webauthn_challenge_id)
    .bind(account_id)
    .bind(pre_auth_session_id)
    .bind(token_hash.as_slice())
    .bind(state)
    .bind(CEREMONY_LIFETIME_MINUTES)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(PasskeyLoginStart {
        challenge_id: webauthn_challenge_id,
        options,
        expires_at_unix,
    }))
}

/// Verify a passkey assertion, update its counter/backup state and create a
/// session in the same transaction that consumes the one-time challenge.
pub async fn finish_login(
    pool: &PgPool,
    webauthn: &Webauthn,
    submission: PasskeyLoginFinish,
) -> Result<Option<SessionTokens>, PasskeyError> {
    if submission
        .device_name
        .as_ref()
        .is_some_and(|name| name.chars().count() > 80 || name.chars().any(char::is_control))
    {
        return Ok(None);
    }
    let Some(token_hash) = parse_pre_auth_token(&submission.pre_auth_token) else {
        return Ok(None);
    };
    let account_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT account_id FROM mfa_challenges \
         WHERE id = $1 AND pre_auth_session_id = $2 AND purpose = 'login' \
           AND method = 'webauthn' AND challenge_hash = $3 AND consumed_at IS NULL \
           AND expires_at > NOW() AND attempts < $4",
    )
    .bind(submission.challenge_id)
    .bind(submission.pre_auth_session_id)
    .bind(token_hash.as_slice())
    .bind(MAX_CEREMONY_ATTEMPTS)
    .fetch_optional(pool)
    .await?;
    let Some(account_id) = account_id else {
        return Ok(None);
    };
    let mut tx = pool.begin().await?;
    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    if active_account.is_none() {
        tx.rollback().await?;
        return Ok(None);
    }
    let row = sqlx::query(
        "SELECT challenge_state FROM mfa_challenges \
         WHERE id = $1 AND account_id = $5 AND pre_auth_session_id = $2 AND purpose = 'login' \
           AND method = 'webauthn' AND challenge_hash = $3 AND consumed_at IS NULL \
           AND expires_at > NOW() AND attempts < $4
           AND EXISTS (
               SELECT 1 FROM mfa_challenges AS password_challenge
               WHERE password_challenge.account_id = mfa_challenges.account_id
                 AND password_challenge.pre_auth_session_id = $2
                 AND password_challenge.purpose = 'login'
                 AND password_challenge.method = 'totp'
                 AND password_challenge.challenge_hash = $3
                 AND password_challenge.consumed_at IS NULL
                 AND password_challenge.expires_at > NOW()
           ) FOR UPDATE",
    )
    .bind(submission.challenge_id)
    .bind(submission.pre_auth_session_id)
    .bind(token_hash.as_slice())
    .bind(MAX_CEREMONY_ATTEMPTS)
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        tx.rollback().await?;
        return Ok(None);
    };
    let state_value: serde_json::Value = row.try_get("challenge_state")?;
    let stored: StoredAuthentication =
        serde_json::from_value(state_value).map_err(|_| PasskeyError::Serialization)?;

    let rows = sqlx::query(
        "SELECT w.mfa_credential_id, w.public_key FROM webauthn_credentials w \
         INNER JOIN mfa_credentials m ON m.id = w.mfa_credential_id \
         WHERE m.account_id = $1 AND m.kind = 'webauthn' AND m.status = 'active' \
         ORDER BY m.created_at, m.id FOR UPDATE OF m, w",
    )
    .bind(account_id)
    .fetch_all(&mut *tx)
    .await?;
    let mut matched: Option<(Uuid, Passkey)> = None;
    for row in rows {
        let factor_id: Uuid = row.try_get("mfa_credential_id")?;
        let public_key: Vec<u8> = row.try_get("public_key")?;
        let passkey: Passkey =
            serde_json::from_slice(&public_key).map_err(|_| PasskeyError::Serialization)?;
        if passkey.cred_id().as_ref() == submission.credential.raw_id.as_ref() {
            matched = Some((factor_id, passkey));
            break;
        }
    }
    let Some((factor_id, mut passkey)) = matched else {
        sqlx::query(
            "UPDATE mfa_challenges SET attempts = attempts + 1, \
             consumed_at = CASE WHEN attempts + 1 >= $2 THEN NOW() ELSE consumed_at END, \
             challenge_state = CASE WHEN attempts + 1 >= $2 THEN NULL ELSE challenge_state END \
             WHERE id = $1 AND consumed_at IS NULL",
        )
        .bind(submission.challenge_id)
        .bind(MAX_CEREMONY_ATTEMPTS)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(None);
    };
    let result = match webauthn.finish_passkey_authentication(&submission.credential, &stored.state)
    {
        Ok(result) if result.user_verified() => result,
        _ => {
            sqlx::query(
                "UPDATE mfa_challenges SET attempts = attempts + 1, \
                 consumed_at = CASE WHEN attempts + 1 >= $2 THEN NOW() ELSE consumed_at END, \
                 challenge_state = CASE WHEN attempts + 1 >= $2 THEN NULL ELSE challenge_state END \
                 WHERE id = $1 AND consumed_at IS NULL",
            )
            .bind(submission.challenge_id)
            .bind(MAX_CEREMONY_ATTEMPTS)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(None);
        }
    };
    if passkey.update_credential(&result).is_none() {
        return Err(PasskeyError::InvalidPasskey);
    }
    let public_key = serde_json::to_vec(&passkey).map_err(|_| PasskeyError::Serialization)?;
    sqlx::query(
        "UPDATE webauthn_credentials SET public_key = $2, backup_eligible = $3, backup_state = $4 \
         WHERE mfa_credential_id = $1",
    )
    .bind(factor_id)
    .bind(public_key)
    .bind(result.backup_eligible())
    .bind(result.backup_state())
    .execute(&mut *tx)
    .await?;
    let consumed = sqlx::query(
        "UPDATE mfa_challenges SET consumed_at = NOW(), challenge_state = NULL \
         WHERE id = $1 AND account_id = $2 AND consumed_at IS NULL",
    )
    .bind(submission.challenge_id)
    .bind(account_id)
    .execute(&mut *tx)
    .await?;
    if consumed.rows_affected() != 1 {
        return Err(PasskeyError::InvalidCeremony);
    }
    sqlx::query(
        "UPDATE mfa_challenges SET consumed_at = NOW(), challenge_state = NULL \
         WHERE account_id = $1 AND pre_auth_session_id = $2 \
           AND purpose = 'login' AND consumed_at IS NULL",
    )
    .bind(account_id)
    .bind(submission.pre_auth_session_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE mfa_credentials SET last_used_at = NOW() WHERE id = $1 AND account_id = $2",
    )
    .bind(factor_id)
    .bind(account_id)
    .execute(&mut *tx)
    .await?;
    let session = create_factor_authenticated_session_in_transaction(
        &mut tx,
        account_id,
        factor_id,
        submission.device_name.as_deref(),
    )
    .await?;
    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'auth.passkey.authenticated', jsonb_build_object('factor_id', $3))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(factor_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(session))
}

pub async fn list_factors(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Vec<PasskeyFactor>, PasskeyError> {
    let rows = sqlx::query(
        "SELECT id, display_name, FLOOR(EXTRACT(EPOCH FROM created_at))::BIGINT AS created_at_unix \
         FROM mfa_credentials WHERE account_id = $1 AND kind = 'webauthn' \
           AND status = 'active' ORDER BY created_at, id",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(PasskeyFactor {
                id: row.try_get("id")?,
                display_name: row.try_get("display_name")?,
                created_at_unix: row.try_get("created_at_unix")?,
            })
        })
        .collect()
}

pub async fn revoke_factor(
    pool: &PgPool,
    account_id: Uuid,
    factor_id: Uuid,
    mfa_authenticated_at_unix: i64,
) -> Result<bool, PasskeyError> {
    if !has_recent_mfa_reauthentication(mfa_authenticated_at_unix) {
        return Err(PasskeyError::RecentMfaRequired);
    }
    let mut tx = pool.begin().await?;
    let account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    if account.is_none() {
        tx.rollback().await?;
        return Ok(false);
    }
    let active_totp_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM mfa_credentials WHERE account_id = $1 AND kind = 'totp' AND status = 'active'",
    )
    .bind(account_id)
    .fetch_one(&mut *tx)
    .await?;
    let active_passkey_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM mfa_credentials WHERE account_id = $1 AND kind = 'webauthn' AND status = 'active'",
    )
    .bind(account_id)
    .fetch_one(&mut *tx)
    .await?;
    if active_totp_count + active_passkey_count <= 1 {
        tx.rollback().await?;
        return Err(PasskeyError::LastActiveFactorRequired);
    }
    let changed = sqlx::query(
        "UPDATE mfa_credentials SET status = 'revoked', revoked_at = NOW() \
         WHERE id = $1 AND account_id = $2 AND kind = 'webauthn' AND status = 'active'",
    )
    .bind(factor_id)
    .bind(account_id)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() != 1 {
        tx.rollback().await?;
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'auth.passkey.revoked', jsonb_build_object('factor_id', $3))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(factor_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

async fn load_passkeys(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Vec<(Uuid, Passkey)>, PasskeyError> {
    let rows = sqlx::query(
        "SELECT w.mfa_credential_id, w.public_key FROM webauthn_credentials w \
         INNER JOIN mfa_credentials m ON m.id = w.mfa_credential_id \
         WHERE m.account_id = $1 AND m.kind = 'webauthn' AND m.status = 'active' \
         ORDER BY m.created_at, m.id",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            let id: Uuid = row.try_get("mfa_credential_id")?;
            let public_key: Vec<u8> = row.try_get("public_key")?;
            let passkey =
                serde_json::from_slice(&public_key).map_err(|_| PasskeyError::Serialization)?;
            Ok((id, passkey))
        })
        .collect()
}

fn parse_pre_auth_token(token: &str) -> Option<[u8; 32]> {
    let encoded = token.strip_prefix(LOGIN_TOKEN_PREFIX)?;
    if encoded.len() != 43
        || !encoded
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return None;
    }
    Some(Sha256::digest(token.as_bytes()).into())
}

fn validate_display_name(value: &str) -> Result<&str, PasskeyError> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 80 || value.chars().any(char::is_control) {
        return Err(PasskeyError::InvalidPasskey);
    }
    Ok(value)
}

fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|database_error| database_error.code().as_deref() == Some("23505"))
}


#[cfg(test)]
mod tests {
    use super::parse_onboarding_token;

    #[test]
    fn initial_passkey_proof_requires_the_exact_prefix_and_256_bit_payload() {
        let valid = format!("am_on_{}", "A".repeat(43));
        assert!(parse_onboarding_token(&valid).is_some());
        assert!(parse_onboarding_token("am_pa_invalid").is_none());
        assert!(parse_onboarding_token("am_on_short").is_none());
    }
}
