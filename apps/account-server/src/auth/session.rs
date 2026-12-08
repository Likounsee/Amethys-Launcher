//! Opaque bearer sessions with short-lived access tokens and rotating refresh tokens.
//!
//! Call `create_authenticated_session` only after password verification and a
//! successful MFA challenge. Plaintext tokens are returned once; PostgreSQL
//! stores only SHA-256 digests. Refresh-token reuse revokes the whole session.

use data_encoding::BASE64URL_NOPAD;
use sha2::{Digest, Sha256};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use thiserror::Error;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::mfa::{
    has_recent_mfa_reauthentication,
    secret::{SecretError, TotpKeyRing},
    verification::{TotpVerificationError, VerifiedTotpAuthentication, verify_active_totp},
};

const ACCESS_TOKEN_PREFIX: &str = "am_at_";
const REFRESH_TOKEN_PREFIX: &str = "am_rt_";
const TOKEN_RANDOM_BYTES: usize = 32;
const TOKEN_HASH_BYTES: usize = 32;
const REFRESH_RECEIPT_TTL_SECONDS: i64 = 86_400;
const REFRESH_RECEIPT_AAD_PREFIX: &[u8] = b"amethys/account/refresh-receipt/v1\0";

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("recent MFA authentication is required")]
    RecentMfaAuthenticationRequired,
    #[error("account is unavailable or has no active MFA factor")]
    AccountNotReady,
    #[error("session is unavailable, expired, or revoked")]
    SessionUnavailable,
    #[error("device name must contain at most 80 printable characters")]
    InvalidDeviceName,
    #[error("refresh-token reuse was detected; the session has been revoked")]
    RefreshTokenReuseDetected,
    #[error("operating-system random generator failed")]
    RandomFailure,
    #[error("refresh receipt serialization failed")]
    ReceiptSerialization,
    #[error("refresh receipt encryption failed")]
    ReceiptCrypto(#[from] SecretError),
    #[error("TOTP reauthentication failed")]
    Totp(#[from] TotpVerificationError),
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
}

pub struct SessionTokens {
    pub session_id: Uuid,
    pub access_token: Zeroizing<String>,
    pub refresh_token: Zeroizing<String>,
    pub access_expires_at_unix: i64,
    pub refresh_expires_at_unix: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionIdentity {
    pub account_id: Uuid,
    pub session_id: Uuid,
    pub access_expires_at_unix: i64,
    /// Trusted time of the last successful MFA verification; refresh does not change it.
    pub mfa_authenticated_at_unix: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub session_id: Uuid,
    pub device_name: Option<String>,
    pub created_at_unix: i64,
    pub last_seen_at_unix: i64,
    pub refresh_expires_at_unix: i64,
    pub is_current: bool,
}

/// Create a session inside a caller-owned transaction. This lets login challenge
/// consumption and session issuance commit or roll back as one operation.
pub(crate) async fn create_authenticated_session_in_transaction(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    verified_totp: VerifiedTotpAuthentication,
    device_name: Option<&str>,
) -> Result<SessionTokens, SessionError> {
    let account_id = verified_totp.account_id;
    let verified_factor_id = verified_totp.credential_id;
    let authenticated_at = verified_totp.authenticated_at_unix;
    if !has_recent_mfa_reauthentication(authenticated_at) {
        return Err(SessionError::RecentMfaAuthenticationRequired);
    }

    create_session_in_transaction(
        transaction,
        account_id,
        Some(verified_factor_id),
        Some(authenticated_at),
        device_name,
    )
    .await
}

/// Create a session after a one-time recovery code has been consumed in the
/// same transaction. The recovery proof is itself a fresh MFA authentication.
pub(crate) async fn create_recovery_authenticated_session_in_transaction(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
    device_name: Option<&str>,
) -> Result<SessionTokens, SessionError> {
    create_session_in_transaction(transaction, account_id, None, None, device_name).await
}

async fn create_session_in_transaction(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
    verified_factor_id: Option<Uuid>,
    mfa_authenticated_at_unix: Option<i64>,
    device_name: Option<&str>,
) -> Result<SessionTokens, SessionError> {
    if device_name.is_some_and(|name| {
        name.chars().count() > 80 || name.chars().any(|character| character.is_control())
    }) {
        return Err(SessionError::InvalidDeviceName);
    }

    let session_id = Uuid::new_v4();
    let access_token = generate_token(ACCESS_TOKEN_PREFIX)?;
    let refresh_token = generate_token(REFRESH_TOKEN_PREFIX)?;
    let access_hash = hash_token(access_token.as_str());
    let refresh_hash = hash_token(refresh_token.as_str());

    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut **transaction)
    .await?;
    if active_account.is_none() {
        return Err(SessionError::AccountNotReady);
    }

    if let Some(verified_factor_id) = verified_factor_id {
        let verified_factor = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM mfa_credentials \
             WHERE id = $1 AND account_id = $2 AND status = 'active' FOR UPDATE",
        )
        .bind(verified_factor_id)
        .bind(account_id)
        .fetch_optional(&mut **transaction)
        .await?;
        if verified_factor.is_none() {
            return Err(SessionError::AccountNotReady);
        }
    }

    let expiry_row = sqlx::query(
        "INSERT INTO account_sessions \
         (id, account_id, device_name, access_token_hash, access_expires_at, refresh_expires_at, \
          mfa_authenticated_at) \
         VALUES ($1, $2, $3, $4, NOW() + INTERVAL '10 minutes', NOW() + INTERVAL '30 days', \
                 COALESCE(to_timestamp($5::BIGINT::DOUBLE PRECISION), NOW())) \
         RETURNING FLOOR(EXTRACT(EPOCH FROM access_expires_at))::BIGINT AS access_expires_at_unix, \
                   FLOOR(EXTRACT(EPOCH FROM refresh_expires_at))::BIGINT AS refresh_expires_at_unix",
    )
    .bind(session_id)
    .bind(account_id)
    .bind(device_name.map(str::trim).filter(|name| !name.is_empty()))
    .bind(access_hash.as_slice())
    .bind(mfa_authenticated_at_unix)
    .fetch_one(&mut **transaction)
    .await?;
    let access_expires_at_unix: i64 = expiry_row.try_get("access_expires_at_unix")?;
    let refresh_expires_at_unix: i64 = expiry_row.try_get("refresh_expires_at_unix")?;

    sqlx::query(
        "INSERT INTO account_session_refresh_tokens (token_hash, session_id) VALUES ($1, $2)",
    )
    .bind(refresh_hash.as_slice())
    .bind(session_id)
    .execute(&mut **transaction)
    .await?;

    insert_session_event(transaction, account_id, session_id, "session.created").await?;

    Ok(SessionTokens {
        session_id,
        access_token,
        refresh_token,
        access_expires_at_unix,
        refresh_expires_at_unix,
    })
}

/// Validate an access token and return its server-resolved identity.
pub async fn authenticate_access_token(
    pool: &PgPool,
    access_token: &str,
) -> Result<Option<SessionIdentity>, SessionError> {
    let Some(token_hash) = parse_and_hash_token(access_token, ACCESS_TOKEN_PREFIX) else {
        return Ok(None);
    };

    let row = sqlx::query(
        "SELECT s.account_id, s.id AS session_id, \
                FLOOR(EXTRACT(EPOCH FROM s.access_expires_at))::BIGINT AS access_expires_at_unix, \
                FLOOR(EXTRACT(EPOCH FROM s.mfa_authenticated_at))::BIGINT AS mfa_authenticated_at_unix \
         FROM account_sessions AS s \
         INNER JOIN accounts AS a ON a.id = s.account_id \
         WHERE s.access_token_hash = $1 AND s.revoked_at IS NULL \
           AND s.access_expires_at > NOW() AND s.refresh_expires_at > NOW() \
           AND a.status = 'active'",
    )
    .bind(token_hash.as_slice())
    .fetch_optional(pool)
    .await?;

    row.map(|row| {
        Ok(SessionIdentity {
            account_id: row.try_get("account_id")?,
            session_id: row.try_get("session_id")?,
            access_expires_at_unix: row.try_get("access_expires_at_unix")?,
            mfa_authenticated_at_unix: row.try_get("mfa_authenticated_at_unix")?,
        })
    })
    .transpose()
}

/// Step up an existing session with a fresh TOTP code.
///
/// The accepted TOTP step is consumed first. The session timestamp is updated
/// only if that exact factor and the current access session are still active.
pub async fn reauthenticate_session_with_totp(
    pool: &PgPool,
    key_ring: &TotpKeyRing,
    account_id: Uuid,
    session_id: Uuid,
    factor_id: Uuid,
    submitted_code: &str,
) -> Result<Option<i64>, SessionError> {
    if !verify_active_totp(pool, key_ring, account_id, factor_id, submitted_code).await? {
        return Ok(None);
    }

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

    let active_factor = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM mfa_credentials \
         WHERE id = $1 AND account_id = $2 AND status = 'active' FOR UPDATE",
    )
    .bind(factor_id)
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if active_factor.is_none() {
        transaction.rollback().await?;
        return Ok(None);
    }

    let authenticated_at = sqlx::query_scalar::<_, i64>(
        "UPDATE account_sessions SET mfa_authenticated_at = NOW() \
         WHERE id = $1 AND account_id = $2 AND revoked_at IS NULL \
           AND access_expires_at > NOW() AND refresh_expires_at > NOW() \
         RETURNING FLOOR(EXTRACT(EPOCH FROM mfa_authenticated_at))::BIGINT",
    )
    .bind(session_id)
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;

    let Some(authenticated_at) = authenticated_at else {
        transaction.rollback().await?;
        return Ok(None);
    };

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'auth.mfa.reauthenticated', \
                 jsonb_build_object('session_id', $3::TEXT, 'factor_id', $4::TEXT))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(session_id)
    .bind(factor_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(Some(authenticated_at))
}

#[derive(Serialize, Deserialize)]
struct RefreshReceiptPayload {
    session_id: Uuid,
    request_id: Uuid,
    access_token: String,
    refresh_token: String,
    access_expires_at_unix: i64,
    refresh_expires_at_unix: i64,
}

impl Drop for RefreshReceiptPayload {
    fn drop(&mut self) {
        self.access_token.zeroize();
        self.refresh_token.zeroize();
    }
}

fn refresh_receipt_context(session_id: Uuid, request_id: Uuid, token_hash: &[u8]) -> Vec<u8> {
    let mut context = Vec::with_capacity(
        REFRESH_RECEIPT_AAD_PREFIX.len() + 16 + 16 + token_hash.len(),
    );
    context.extend_from_slice(REFRESH_RECEIPT_AAD_PREFIX);
    context.extend_from_slice(session_id.as_bytes());
    context.extend_from_slice(request_id.as_bytes());
    context.extend_from_slice(token_hash);
    context
}

/// Rotate a refresh token with a durable idempotency receipt.
///
/// A retry is accepted only when it presents the same random request UUID and
/// the original refresh token. A different request UUID is still treated as
/// token theft and revokes the session. The response is AEAD-encrypted and
/// committed atomically with token consumption and successor creation.
pub async fn rotate_refresh_token_idempotent(
    pool: &PgPool,
    key_ring: &TotpKeyRing,
    refresh_token: &str,
    request_id: Uuid,
) -> Result<SessionTokens, SessionError> {
    if request_id.is_nil() {
        return Err(SessionError::SessionUnavailable);
    }
    let token_hash = parse_and_hash_token(refresh_token, REFRESH_TOKEN_PREFIX)
        .ok_or(SessionError::SessionUnavailable)?;

    let mut transaction = pool.begin().await?;

    // Bound cleanup work per request; the expiry index keeps this predictable.
    sqlx::query(
        "WITH expired AS ( \\
             SELECT refresh_token_hash FROM account_session_refresh_receipts \\
             WHERE expires_at <= NOW() ORDER BY expires_at LIMIT 100 \\
         ) DELETE FROM account_session_refresh_receipts AS receipt \\
           USING expired WHERE receipt.refresh_token_hash = expired.refresh_token_hash",
    )
    .execute(&mut *transaction)
    .await?;

    let token_row = sqlx::query(
        "SELECT session_id, used_at IS NOT NULL AS was_used \\
         FROM account_session_refresh_tokens WHERE token_hash = $1 FOR UPDATE",
    )
    .bind(token_hash.as_slice())
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(SessionError::SessionUnavailable)?;

    let session_id: Uuid = token_row.try_get("session_id")?;
    let was_used: bool = token_row.try_get("was_used")?;

    if was_used {
        let receipt = sqlx::query(
            "SELECT key_version, ciphertext FROM account_session_refresh_receipts \\
             WHERE refresh_token_hash = $1 AND request_id = $2 AND session_id = $3 \\
               AND expires_at > NOW()",
        )
        .bind(token_hash.as_slice())
        .bind(request_id)
        .bind(session_id)
        .fetch_optional(&mut *transaction)
        .await?;

        if let Some(receipt) = receipt {
            let session_active = sqlx::query_scalar::<_, bool>(
                "SELECT sessions.revoked_at IS NULL \\
                        AND sessions.refresh_expires_at > NOW() \\
                        AND accounts.status = 'active' \\
                 FROM account_sessions AS sessions \\
                 JOIN accounts ON accounts.id = sessions.account_id \\
                 WHERE sessions.id = $1",
            )
            .bind(session_id)
            .fetch_optional(&mut *transaction)
            .await?
            .unwrap_or(false);

            if session_active {
                let key_version: String = receipt.try_get("key_version")?;
                let ciphertext: Vec<u8> = receipt.try_get("ciphertext")?;
                let context =
                    refresh_receipt_context(session_id, request_id, token_hash.as_slice());
                if let Ok(plaintext) =
                    key_ring.decrypt_with_context(&key_version, &context, &ciphertext)
                    && let Ok(payload) =
                        serde_json::from_slice::<RefreshReceiptPayload>(&plaintext)
                    && payload.session_id == session_id
                    && payload.request_id == request_id
                {
                    transaction.commit().await?;
                    return Ok(SessionTokens {
                        session_id,
                        access_token: Zeroizing::new(payload.access_token.clone()),
                        refresh_token: Zeroizing::new(payload.refresh_token.clone()),
                        access_expires_at_unix: payload.access_expires_at_unix,
                        refresh_expires_at_unix: payload.refresh_expires_at_unix,
                    });
                }
            }
        }

        // No valid matching receipt: preserve strict replay detection.
        let account_id = sqlx::query_scalar::<_, Uuid>(
            "UPDATE account_sessions SET revoked_at = NOW() \\
             WHERE id = $1 AND revoked_at IS NULL RETURNING account_id",
        )
        .bind(session_id)
        .fetch_optional(&mut *transaction)
        .await?;
        if let Some(account_id) = account_id {
            insert_session_event(
                &mut transaction,
                account_id,
                session_id,
                "session.refresh_reuse_detected",
            )
            .await?;
        }
        transaction.commit().await?;
        return Err(SessionError::RefreshTokenReuseDetected);
    }

    let session_row = sqlx::query(
        "SELECT account_id, refresh_expires_at > NOW() AS refresh_is_valid, \\
                FLOOR(EXTRACT(EPOCH FROM refresh_expires_at))::BIGINT AS refresh_expires_at_unix, \\
                revoked_at IS NULL AS is_active \\
         FROM account_sessions WHERE id = $1 FOR UPDATE",
    )
    .bind(session_id)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(SessionError::SessionUnavailable)?;

    let account_id: Uuid = session_row.try_get("account_id")?;
    let refresh_is_valid: bool = session_row.try_get("refresh_is_valid")?;
    let refresh_expires_at_unix: i64 = session_row.try_get("refresh_expires_at_unix")?;
    let is_active: bool = session_row.try_get("is_active")?;
    if !refresh_is_valid || !is_active {
        transaction.rollback().await?;
        return Err(SessionError::SessionUnavailable);
    }

    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active'",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if active_account.is_none() {
        transaction.rollback().await?;
        return Err(SessionError::SessionUnavailable);
    }

    let access_token = generate_token(ACCESS_TOKEN_PREFIX)?;
    let next_refresh_token = generate_token(REFRESH_TOKEN_PREFIX)?;
    let access_hash = hash_token(access_token.as_str());
    let next_refresh_hash = hash_token(next_refresh_token.as_str());

    let consumed = sqlx::query(
        "UPDATE account_session_refresh_tokens SET used_at = NOW(), replaced_by_hash = $2 \\
         WHERE token_hash = $1 AND used_at IS NULL",
    )
    .bind(token_hash.as_slice())
    .bind(next_refresh_hash.as_slice())
    .execute(&mut *transaction)
    .await?;
    if consumed.rows_affected() != 1 {
        transaction.rollback().await?;
        return Err(SessionError::SessionUnavailable);
    }

    sqlx::query(
        "INSERT INTO account_session_refresh_tokens (token_hash, session_id) VALUES ($1, $2)",
    )
    .bind(next_refresh_hash.as_slice())
    .bind(session_id)
    .execute(&mut *transaction)
    .await?;

    let access_expires_at_unix = sqlx::query_scalar::<_, i64>(
        "UPDATE account_sessions SET access_token_hash = $2, \\
         access_expires_at = NOW() + INTERVAL '10 minutes', last_seen_at = NOW() \\
         WHERE id = $1 \\
         RETURNING FLOOR(EXTRACT(EPOCH FROM access_expires_at))::BIGINT",
    )
    .bind(session_id)
    .bind(access_hash.as_slice())
    .fetch_one(&mut *transaction)
    .await?;

    let payload = RefreshReceiptPayload {
        session_id,
        request_id,
        access_token: access_token.to_string(),
        refresh_token: next_refresh_token.to_string(),
        access_expires_at_unix,
        refresh_expires_at_unix,
    };
    let serialized = Zeroizing::new(
        serde_json::to_vec(&payload).map_err(|_| SessionError::ReceiptSerialization)?,
    );
    let context = refresh_receipt_context(session_id, request_id, token_hash.as_slice());
    let (key_version, ciphertext) =
        key_ring.encrypt_with_context(&context, serialized.as_slice())?;
    sqlx::query(
        "INSERT INTO account_session_refresh_receipts \\
         (refresh_token_hash, request_id, session_id, key_version, ciphertext, expires_at) \\
         VALUES ($1, $2, $3, $4, $5, NOW() + ($6::DOUBLE PRECISION * INTERVAL '1 second'))",
    )
    .bind(token_hash.as_slice())
    .bind(request_id)
    .bind(session_id)
    .bind(key_version)
    .bind(ciphertext)
    .bind(REFRESH_RECEIPT_TTL_SECONDS)
    .execute(&mut *transaction)
    .await?;

    insert_session_event(
        &mut transaction,
        account_id,
        session_id,
        "session.refreshed",
    )
    .await?;
    transaction.commit().await?;

    Ok(SessionTokens {
        session_id,
        access_token,
        refresh_token: next_refresh_token,
        access_expires_at_unix,
        refresh_expires_at_unix,
    })
}

/// Rotate a refresh token. A previously consumed token is treated as replay
/// and revokes the associated session, including any newly issued access token.
pub async fn rotate_refresh_token(
    pool: &PgPool,
    refresh_token: &str,
) -> Result<SessionTokens, SessionError> {
    let token_hash = parse_and_hash_token(refresh_token, REFRESH_TOKEN_PREFIX)
        .ok_or(SessionError::SessionUnavailable)?;

    let mut transaction = pool.begin().await?;
    let token_row = sqlx::query(
        "SELECT session_id, used_at IS NOT NULL AS was_used \
         FROM account_session_refresh_tokens WHERE token_hash = $1 FOR UPDATE",
    )
    .bind(token_hash.as_slice())
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(SessionError::SessionUnavailable)?;

    let session_id: Uuid = token_row.try_get("session_id")?;
    let was_used: bool = token_row.try_get("was_used")?;

    if was_used {
        let account_id = sqlx::query_scalar::<_, Uuid>(
            "UPDATE account_sessions SET revoked_at = NOW() \
             WHERE id = $1 AND revoked_at IS NULL RETURNING account_id",
        )
        .bind(session_id)
        .fetch_optional(&mut *transaction)
        .await?;

        if let Some(account_id) = account_id {
            insert_session_event(
                &mut transaction,
                account_id,
                session_id,
                "session.refresh_reuse_detected",
            )
            .await?;
        }
        transaction.commit().await?;
        return Err(SessionError::RefreshTokenReuseDetected);
    }

    let session_row = sqlx::query(
        "SELECT account_id, refresh_expires_at > NOW() AS refresh_is_valid, \
                FLOOR(EXTRACT(EPOCH FROM refresh_expires_at))::BIGINT AS refresh_expires_at_unix, \
                revoked_at IS NULL AS is_active \
         FROM account_sessions WHERE id = $1 FOR UPDATE",
    )
    .bind(session_id)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(SessionError::SessionUnavailable)?;

    let account_id: Uuid = session_row.try_get("account_id")?;
    let refresh_is_valid: bool = session_row.try_get("refresh_is_valid")?;
    let refresh_expires_at_unix: i64 = session_row.try_get("refresh_expires_at_unix")?;
    let is_active: bool = session_row.try_get("is_active")?;
    if !refresh_is_valid || !is_active {
        transaction.rollback().await?;
        return Err(SessionError::SessionUnavailable);
    }

    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active'",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if active_account.is_none() {
        transaction.rollback().await?;
        return Err(SessionError::SessionUnavailable);
    }

    let access_token = generate_token(ACCESS_TOKEN_PREFIX)?;
    let next_refresh_token = generate_token(REFRESH_TOKEN_PREFIX)?;
    let access_hash = hash_token(access_token.as_str());
    let next_refresh_hash = hash_token(next_refresh_token.as_str());

    let consumed = sqlx::query(
        "UPDATE account_session_refresh_tokens SET used_at = NOW(), replaced_by_hash = $2 \
         WHERE token_hash = $1 AND used_at IS NULL",
    )
    .bind(token_hash.as_slice())
    .bind(next_refresh_hash.as_slice())
    .execute(&mut *transaction)
    .await?;
    if consumed.rows_affected() != 1 {
        transaction.rollback().await?;
        return Err(SessionError::SessionUnavailable);
    }

    sqlx::query(
        "INSERT INTO account_session_refresh_tokens (token_hash, session_id) VALUES ($1, $2)",
    )
    .bind(next_refresh_hash.as_slice())
    .bind(session_id)
    .execute(&mut *transaction)
    .await?;

    let access_expires_at_unix = sqlx::query_scalar::<_, i64>(
        "UPDATE account_sessions SET access_token_hash = $2, \
         access_expires_at = NOW() + INTERVAL '10 minutes', last_seen_at = NOW() \
         WHERE id = $1 \
         RETURNING FLOOR(EXTRACT(EPOCH FROM access_expires_at))::BIGINT",
    )
    .bind(session_id)
    .bind(access_hash.as_slice())
    .fetch_one(&mut *transaction)
    .await?;

    insert_session_event(
        &mut transaction,
        account_id,
        session_id,
        "session.refreshed",
    )
    .await?;
    transaction.commit().await?;

    Ok(SessionTokens {
        session_id,
        access_token,
        refresh_token: next_refresh_token,
        access_expires_at_unix,
        refresh_expires_at_unix,
    })
}

/// List active, unexpired sessions without exposing bearer tokens or token hashes.
pub async fn list_active_sessions(
    pool: &PgPool,
    account_id: Uuid,
    current_session_id: Uuid,
) -> Result<Vec<SessionSummary>, SessionError> {
    let rows = sqlx::query(
        "SELECT s.id, s.device_name, \
                FLOOR(EXTRACT(EPOCH FROM s.created_at))::BIGINT AS created_at_unix, \
                FLOOR(EXTRACT(EPOCH FROM s.last_seen_at))::BIGINT AS last_seen_at_unix, \
                FLOOR(EXTRACT(EPOCH FROM s.refresh_expires_at))::BIGINT AS refresh_expires_at_unix \
         FROM account_sessions AS s \
         INNER JOIN accounts AS a ON a.id = s.account_id AND a.status = 'active' \
         WHERE s.account_id = $1 AND s.revoked_at IS NULL \
           AND s.refresh_expires_at > NOW() \
         ORDER BY s.last_seen_at DESC, s.id",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?;

    rows.into_iter()
        .map(|row| {
            let session_id: Uuid = row.try_get("id")?;
            Ok(SessionSummary {
                session_id,
                device_name: row.try_get("device_name")?,
                created_at_unix: row.try_get("created_at_unix")?,
                last_seen_at_unix: row.try_get("last_seen_at_unix")?,
                refresh_expires_at_unix: row.try_get("refresh_expires_at_unix")?,
                is_current: session_id == current_session_id,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map_err(SessionError::Database)
}

/// Revoke the authenticated session without requiring step-up MFA.
/// Logout must remain possible even when the session's MFA freshness has elapsed.
pub async fn revoke_current_session(
    pool: &PgPool,
    account_id: Uuid,
    current_session_id: Uuid,
) -> Result<bool, SessionError> {
    let mut transaction = pool.begin().await?;
    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if active_account.is_none() {
        transaction.rollback().await?;
        return Ok(false);
    }

    let revoked = sqlx::query_scalar::<_, Uuid>(
        "UPDATE account_sessions SET revoked_at = NOW() \
         WHERE id = $1 AND account_id = $2 AND revoked_at IS NULL \
         RETURNING id",
    )
    .bind(current_session_id)
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;

    if revoked.is_some() {
        insert_session_event(
            &mut transaction,
            account_id,
            current_session_id,
            "session.revoked",
        )
        .await?;
    }
    transaction.commit().await?;
    Ok(revoked.is_some())
}

/// Revoke a session after a recent MFA reauthentication.
pub async fn revoke_session(
    pool: &PgPool,
    account_id: Uuid,
    current_session_id: Uuid,
    target_session_id: Uuid,
) -> Result<bool, SessionError> {
    let mut transaction = pool.begin().await?;
    require_recent_session_mfa(&mut transaction, account_id, current_session_id).await?;

    let result = sqlx::query(
        "UPDATE account_sessions SET revoked_at = NOW() \
         WHERE id = $1 AND account_id = $2 AND revoked_at IS NULL",
    )
    .bind(target_session_id)
    .bind(account_id)
    .execute(&mut *transaction)
    .await?;

    if result.rows_affected() == 1 {
        insert_session_event(
            &mut transaction,
            account_id,
            target_session_id,
            "session.revoked",
        )
        .await?;
    }
    transaction.commit().await?;
    Ok(result.rows_affected() == 1)
}

/// Revoke every other session while preserving the currently authenticated one.
pub async fn revoke_other_sessions(
    pool: &PgPool,
    account_id: Uuid,
    current_session_id: Uuid,
) -> Result<u64, SessionError> {
    let mut transaction = pool.begin().await?;
    require_recent_session_mfa(&mut transaction, account_id, current_session_id).await?;

    let result = sqlx::query(
        "UPDATE account_sessions SET revoked_at = NOW() \
         WHERE account_id = $1 AND id <> $2 AND revoked_at IS NULL",
    )
    .bind(account_id)
    .bind(current_session_id)
    .execute(&mut *transaction)
    .await?;

    if result.rows_affected() > 0 {
        insert_session_event(
            &mut transaction,
            account_id,
            current_session_id,
            "session.revoked_others",
        )
        .await?;
    }
    transaction.commit().await?;
    Ok(result.rows_affected())
}

/// Enforce step-up from the timestamp persisted on the locked current session;
/// never trust an MFA timestamp supplied by an HTTP client. Lock order is
/// account then session, matching account/factor security operations.
async fn require_recent_session_mfa(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
    current_session_id: Uuid,
) -> Result<(), SessionError> {
    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut **transaction)
    .await?;
    if active_account.is_none() {
        return Err(SessionError::SessionUnavailable);
    }

    let authenticated_at = sqlx::query_scalar::<_, i64>(
        "SELECT FLOOR(EXTRACT(EPOCH FROM mfa_authenticated_at))::BIGINT \
         FROM account_sessions WHERE id = $1 AND account_id = $2 \
           AND revoked_at IS NULL AND access_expires_at > NOW() \
           AND refresh_expires_at > NOW() FOR UPDATE",
    )
    .bind(current_session_id)
    .bind(account_id)
    .fetch_optional(&mut **transaction)
    .await?
    .ok_or(SessionError::SessionUnavailable)?;

    if !has_recent_mfa_reauthentication(authenticated_at) {
        return Err(SessionError::RecentMfaAuthenticationRequired);
    }
    Ok(())
}

async fn insert_session_event(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
    session_id: Uuid,
    event_type: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO account_session_security_events (id, account_id, session_id, event_type) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(session_id)
    .bind(event_type)
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

fn generate_token(prefix: &str) -> Result<Zeroizing<String>, SessionError> {
    let mut random = Zeroizing::new([0_u8; TOKEN_RANDOM_BYTES]);
    getrandom::fill(&mut *random).map_err(|_| SessionError::RandomFailure)?;

    let encoded = Zeroizing::new(BASE64URL_NOPAD.encode(&*random));
    let mut token = Zeroizing::new(String::with_capacity(prefix.len() + encoded.len()));
    token.push_str(prefix);
    token.push_str(&encoded);
    Ok(token)
}

fn parse_and_hash_token(token: &str, prefix: &str) -> Option<[u8; TOKEN_HASH_BYTES]> {
    let encoded = token.strip_prefix(prefix)?;
    if encoded.len() != 43
        || !encoded
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return None;
    }
    Some(hash_token(token))
}

fn hash_token(token: &str) -> [u8; TOKEN_HASH_BYTES] {
    Sha256::digest(token.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::{ACCESS_TOKEN_PREFIX, REFRESH_TOKEN_PREFIX, generate_token, parse_and_hash_token};

    #[test]
    fn tokens_are_opaque_well_formed_and_type_separated() {
        let access = generate_token(ACCESS_TOKEN_PREFIX).expect("access token");
        let refresh = generate_token(REFRESH_TOKEN_PREFIX).expect("refresh token");

        assert_eq!(access.len(), ACCESS_TOKEN_PREFIX.len() + 43);
        assert_eq!(refresh.len(), REFRESH_TOKEN_PREFIX.len() + 43);
        assert!(parse_and_hash_token(access.as_str(), ACCESS_TOKEN_PREFIX).is_some());
        assert!(parse_and_hash_token(refresh.as_str(), REFRESH_TOKEN_PREFIX).is_some());
        assert!(parse_and_hash_token(access.as_str(), REFRESH_TOKEN_PREFIX).is_none());
        assert!(parse_and_hash_token("am_at_invalid", ACCESS_TOKEN_PREFIX).is_none());
        assert_ne!(
            parse_and_hash_token(access.as_str(), ACCESS_TOKEN_PREFIX),
            parse_and_hash_token(refresh.as_str(), REFRESH_TOKEN_PREFIX)
        );
    }
}
