//! One-time recovery-code generation, Argon2id hashing, and consumption.

use argon2::Argon2;
use data_encoding::BASE32_NOPAD;
use sqlx::{PgPool, Row};
use subtle::ConstantTimeEq;
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::has_recent_mfa_reauthentication;

const RECOVERY_CODE_COUNT: usize = 10;
const RECOVERY_CODE_FORMAT_VERSION: u8 = 1;
const RECOVERY_CODE_BYTES: usize = 16;
const RECOVERY_CODE_SALT_BYTES: usize = 16;
const RECOVERY_CODE_HASH_BYTES: usize = 32;
const RECOVERY_CODE_STORAGE_BYTES: usize = 1 + RECOVERY_CODE_SALT_BYTES + RECOVERY_CODE_HASH_BYTES;
const RECOVERY_CODE_CHARACTERS: usize = 26;

#[derive(Debug, Error)]
pub enum RecoveryCodeError {
    #[error("recent MFA reauthentication is required")]
    RecentAuthenticationRequired,
    #[error("account is unavailable")]
    AccountUnavailable,
    #[error("at least one active MFA factor is required")]
    ActiveFactorRequired,
    #[error("operating-system random generator failed")]
    RandomFailure,
    #[error("Argon2id operation failed")]
    HashFailure,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
}

/// Generate ten one-time recovery codes and atomically replace the previous set.
///
/// Codes contain 128 bits of random entropy, are returned only once, and are
/// stored as a random salt followed by a 32-byte Argon2id hash. The caller must
/// display them once to the account owner and must never log or persist the
/// returned plaintext values.
pub async fn generate_recovery_codes(
    pool: &PgPool,
    account_id: Uuid,
    reauthenticated_at_unix: i64,
) -> Result<Vec<Zeroizing<String>>, RecoveryCodeError> {
    if !has_recent_mfa_reauthentication(reauthenticated_at_unix) {
        return Err(RecoveryCodeError::RecentAuthenticationRequired);
    }

    let RecoveryCodeMaterial {
        codes,
        stored_hashes,
    } = generate_recovery_code_material()?;
    let mut transaction = pool.begin().await?;
    lock_active_account(&mut transaction, account_id).await?;
    persist_recovery_code_set(&mut transaction, account_id, stored_hashes).await?;
    transaction.commit().await?;
    Ok(codes)
}

/// Regenerate recovery codes after validating recent MFA freshness from the
/// currently active, locked database session (not a timestamp copied from a
/// request or a stale middleware snapshot).
pub async fn generate_recovery_codes_for_session(
    pool: &PgPool,
    account_id: Uuid,
    session_id: Uuid,
) -> Result<Vec<Zeroizing<String>>, RecoveryCodeError> {
    let preliminary_authenticated_at = sqlx::query_scalar::<_, i64>(
        "SELECT FLOOR(EXTRACT(EPOCH FROM mfa_authenticated_at))::BIGINT \
         FROM account_sessions WHERE id = $1 AND account_id = $2 \
           AND revoked_at IS NULL AND access_expires_at > NOW() \
           AND refresh_expires_at > NOW()",
    )
    .bind(session_id)
    .bind(account_id)
    .fetch_optional(pool)
    .await?
    .ok_or(RecoveryCodeError::AccountUnavailable)?;
    if !has_recent_mfa_reauthentication(preliminary_authenticated_at) {
        return Err(RecoveryCodeError::RecentAuthenticationRequired);
    }

    let RecoveryCodeMaterial {
        codes,
        stored_hashes,
    } = generate_recovery_code_material()?;
    let mut transaction = pool.begin().await?;
    lock_active_account(&mut transaction, account_id).await?;

    let authenticated_at = sqlx::query_scalar::<_, i64>(
        "SELECT FLOOR(EXTRACT(EPOCH FROM mfa_authenticated_at))::BIGINT \
         FROM account_sessions WHERE id = $1 AND account_id = $2 \
           AND revoked_at IS NULL AND access_expires_at > NOW() \
           AND refresh_expires_at > NOW() FOR UPDATE",
    )
    .bind(session_id)
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(RecoveryCodeError::AccountUnavailable)?;
    if !has_recent_mfa_reauthentication(authenticated_at) {
        return Err(RecoveryCodeError::RecentAuthenticationRequired);
    }

    persist_recovery_code_set(&mut transaction, account_id, stored_hashes).await?;
    transaction.commit().await?;
    Ok(codes)
}

pub(crate) struct RecoveryCodeMaterial {
    pub(crate) codes: Vec<Zeroizing<String>>,
    pub(crate) stored_hashes: Vec<Vec<u8>>,
}

pub(crate) fn generate_recovery_code_material() -> Result<RecoveryCodeMaterial, RecoveryCodeError> {
    let argon2 = Argon2::default();
    let mut codes = Vec::with_capacity(RECOVERY_CODE_COUNT);
    let mut stored_hashes = Vec::with_capacity(RECOVERY_CODE_COUNT);

    while codes.len() < RECOVERY_CODE_COUNT {
        let mut random = Zeroizing::new([0_u8; RECOVERY_CODE_BYTES]);
        getrandom::fill(&mut *random).map_err(|_| RecoveryCodeError::RandomFailure)?;
        let code = Zeroizing::new(BASE32_NOPAD.encode(&random[..]));

        if codes
            .iter()
            .any(|existing: &Zeroizing<String>| existing.as_str() == code.as_str())
        {
            continue;
        }

        stored_hashes.push(hash_recovery_code(&argon2, code.as_str())?);
        codes.push(code);
    }
    Ok(RecoveryCodeMaterial {
        codes,
        stored_hashes,
    })
}

async fn lock_active_account(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
) -> Result<(), RecoveryCodeError> {
    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut **transaction)
    .await?;
    if active_account.is_none() {
        return Err(RecoveryCodeError::AccountUnavailable);
    }
    Ok(())
}

pub(crate) async fn persist_recovery_code_set(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
    stored_hashes: Vec<Vec<u8>>,
) -> Result<(), RecoveryCodeError> {
    let has_active_factor = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM mfa_credentials \
         WHERE account_id = $1 AND status = 'active')",
    )
    .bind(account_id)
    .fetch_one(&mut **transaction)
    .await?;
    if !has_active_factor {
        return Err(RecoveryCodeError::ActiveFactorRequired);
    }

    sqlx::query("DELETE FROM mfa_recovery_codes WHERE account_id = $1")
        .bind(account_id)
        .execute(&mut **transaction)
        .await?;

    for code_hash in stored_hashes {
        sqlx::query(
            "INSERT INTO mfa_recovery_codes (id, account_id, code_hash) \
             VALUES ($1, $2, $3)",
        )
        .bind(Uuid::new_v4())
        .bind(account_id)
        .bind(code_hash)
        .execute(&mut **transaction)
        .await?;
    }

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'mfa.recovery_codes.regenerated', \
                 jsonb_build_object('count', $3))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(i64::try_from(RECOVERY_CODE_COUNT).expect("10 fits in BIGINT"))
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

/// Find a matching unused recovery code without consuming it. The caller
/// must re-check and consume the returned ID under the account row lock.
pub(crate) async fn find_recovery_code_id(
    pool: &PgPool,
    account_id: Uuid,
    submitted_code: &str,
) -> Result<Option<Uuid>, RecoveryCodeError> {
    let Some(normalized_code) = normalize_recovery_code(submitted_code) else {
        return Ok(None);
    };

    let rows = sqlx::query(
        "SELECT r.id, r.code_hash \
         FROM mfa_recovery_codes AS r \
         INNER JOIN accounts AS a ON a.id = r.account_id \
         WHERE r.account_id = $1 AND r.consumed_at IS NULL AND a.status = 'active' \
         ORDER BY r.created_at, r.id",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?;

    let argon2 = Argon2::default();
    let mut matched_id = None;
    for row in rows {
        let recovery_code_id: Uuid = row.try_get("id")?;
        let stored_hash: Vec<u8> = row.try_get("code_hash")?;
        if verify_recovery_code(&argon2, normalized_code.as_str(), &stored_hash)? {
            matched_id = Some(recovery_code_id);
        }
    }
    Ok(matched_id)
}

/// Consume a previously matched code and record the security event in the
/// caller's transaction. Account-row locking must precede this operation.
pub(crate) async fn consume_recovery_code_in_transaction(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
    recovery_code_id: Uuid,
) -> Result<bool, RecoveryCodeError> {
    let result = sqlx::query(
        "UPDATE mfa_recovery_codes SET consumed_at = NOW() \
         WHERE id = $1 AND account_id = $2 AND consumed_at IS NULL",
    )
    .bind(recovery_code_id)
    .bind(account_id)
    .execute(&mut **transaction)
    .await?;
    if result.rows_affected() != 1 {
        return Ok(false);
    }

    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type, metadata) \
         VALUES ($1, $2, 'mfa.recovery_code.consumed', \
                 jsonb_build_object('recovery_code_id', $3::TEXT))",
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(recovery_code_id)
    .execute(&mut **transaction)
    .await?;
    Ok(true)
}

/// Consume a recovery code once. Concurrent submissions of the same code
/// cannot both succeed, and no plaintext recovery code is ever stored.
pub async fn consume_recovery_code(
    pool: &PgPool,
    account_id: Uuid,
    submitted_code: &str,
) -> Result<bool, RecoveryCodeError> {
    let Some(recovery_code_id) = find_recovery_code_id(pool, account_id, submitted_code).await?
    else {
        return Ok(false);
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
        return Ok(false);
    }

    let consumed =
        consume_recovery_code_in_transaction(&mut transaction, account_id, recovery_code_id)
            .await?;
    if !consumed {
        transaction.rollback().await?;
        return Ok(false);
    }

    transaction.commit().await?;
    Ok(true)
}

fn hash_recovery_code(argon2: &Argon2<'_>, code: &str) -> Result<Vec<u8>, RecoveryCodeError> {
    let mut salt = [0_u8; RECOVERY_CODE_SALT_BYTES];
    getrandom::fill(&mut salt).map_err(|_| RecoveryCodeError::RandomFailure)?;

    let mut hash = Zeroizing::new([0_u8; RECOVERY_CODE_HASH_BYTES]);
    argon2
        .hash_password_into(code.as_bytes(), &salt, &mut *hash)
        .map_err(|_| RecoveryCodeError::HashFailure)?;

    let mut stored = Vec::with_capacity(RECOVERY_CODE_STORAGE_BYTES);
    stored.push(RECOVERY_CODE_FORMAT_VERSION);
    stored.extend_from_slice(&salt);
    stored.extend_from_slice(&*hash);
    Ok(stored)
}

fn verify_recovery_code(
    argon2: &Argon2<'_>,
    code: &str,
    stored: &[u8],
) -> Result<bool, RecoveryCodeError> {
    if stored.len() != RECOVERY_CODE_STORAGE_BYTES || stored[0] != RECOVERY_CODE_FORMAT_VERSION {
        return Ok(false);
    }

    let (salt, expected_hash) = stored[1..].split_at(RECOVERY_CODE_SALT_BYTES);
    let mut actual_hash = Zeroizing::new([0_u8; RECOVERY_CODE_HASH_BYTES]);
    argon2
        .hash_password_into(code.as_bytes(), salt, &mut *actual_hash)
        .map_err(|_| RecoveryCodeError::HashFailure)?;

    Ok(actual_hash.as_slice().ct_eq(expected_hash).unwrap_u8() == 1)
}

fn normalize_recovery_code(submitted: &str) -> Option<Zeroizing<String>> {
    let normalized = Zeroizing::new(
        submitted
            .chars()
            .filter(|character| !matches!(character, '-' | ' ' | '\t'))
            .map(|character| character.to_ascii_uppercase())
            .collect::<String>(),
    );

    if normalized.len() != RECOVERY_CODE_CHARACTERS
        || !normalized
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || (b'2'..=b'7').contains(&byte))
    {
        return None;
    }

    Some(normalized)
}
