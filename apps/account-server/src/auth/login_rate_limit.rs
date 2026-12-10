//! PostgreSQL-backed password-login attempt limiter.
//!
//! Every configured HMAC key is written during the rotation overlap. This lets
//! instances on the old and new key-ring configurations share the old digest
//! until the old key can safely be retired.

use std::sync::Arc;

use hmac::{Hmac, Mac};
use sha2::Sha256;
use sqlx::PgPool;
use thiserror::Error;
use zeroize::Zeroizing;

type HmacSha256 = Hmac<Sha256>;

const MAX_ACTIVE_KEYS: i64 = 10_000;
const MAX_HMAC_KEYS: usize = 3;

#[derive(Clone)]
struct VersionedKey {
    id: String,
    secret: Arc<Zeroizing<[u8; 32]>>,
}

#[derive(Clone)]
pub struct LoginRateLimitKeyRing {
    active_key_id: String,
    keys: Vec<VersionedKey>,
}

impl std::fmt::Debug for LoginRateLimitKeyRing {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LoginRateLimitKeyRing")
            .field("active_key_id", &self.active_key_id)
            .field(
                "key_ids",
                &self.keys.iter().map(|key| &key.id).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl LoginRateLimitKeyRing {
    pub fn new(
        active_key_id: &str,
        keys: impl IntoIterator<Item = (String, [u8; 32])>,
    ) -> Result<Self, LoginRateLimitKeyRingError> {
        if active_key_id.is_empty() || active_key_id.len() > 32 {
            return Err(LoginRateLimitKeyRingError::InvalidKeyId);
        }

        let mut parsed = Vec::new();
        for (id, secret) in keys {
            // Wrap each secret before validating the entry so every early return
            // also clears the key material already received by this constructor.
            let secret = Arc::new(Zeroizing::new(secret));
            if parsed.len() >= MAX_HMAC_KEYS {
                return Err(LoginRateLimitKeyRingError::TooManyKeys);
            }
            if id.is_empty()
                || id.len() > 32
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
                || parsed.iter().any(|key: &VersionedKey| key.id == id)
            {
                return Err(LoginRateLimitKeyRingError::InvalidKeyId);
            }
            parsed.push(VersionedKey { id, secret });
        }

        if parsed.is_empty() || !parsed.iter().any(|key| key.id == active_key_id) {
            return Err(LoginRateLimitKeyRingError::ActiveKeyMissing);
        }

        Ok(Self {
            active_key_id: active_key_id.to_owned(),
            keys: parsed,
        })
    }

    fn digests(&self, subject_kind: &str, value: &str) -> Vec<(String, Vec<u8>)> {
        self.keys
            .iter()
            .map(|key| {
                let mut mac = HmacSha256::new_from_slice(key.secret.as_ref().as_ref())
                    .expect("HMAC accepts keys of every length");
                mac.update(b"amethys-account-password-login-v1\0");
                mac.update(subject_kind.as_bytes());
                mac.update(b"\0");
                mac.update(value.as_bytes());
                (key.id.clone(), mac.finalize().into_bytes().to_vec())
            })
            .collect()
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LoginRateLimitKeyRingError {
    #[error("invalid login rate-limit HMAC key identifier")]
    InvalidKeyId,
    #[error("active login rate-limit HMAC key is missing")]
    ActiveKeyMissing,
    #[error("too many overlapping login rate-limit HMAC keys")]
    TooManyKeys,
}

#[derive(Debug, Error)]
pub enum LoginRateLimitError {
    #[error("shared login rate-limit storage is unavailable")]
    Database(#[from] sqlx::Error),
    #[error("shared login rate-limit key capacity has been reached")]
    CapacityExceeded,
}

#[derive(Clone)]
pub struct LoginAttemptLimiter {
    key_ring: Arc<LoginRateLimitKeyRing>,
    email_limit: i64,
    ip_limit: Option<i64>,
}

impl LoginAttemptLimiter {
    pub fn new(key_ring: Arc<LoginRateLimitKeyRing>, email_limit: u32, ip_limit: u32) -> Self {
        Self {
            key_ring,
            email_limit: i64::from(email_limit.max(1)),
            ip_limit: (ip_limit > 0).then_some(i64::from(ip_limit)),
        }
    }

    /// Atomically checks and records one password-login attempt for both subjects.
    /// Blocked attempts are recorded too, so parallel requests cannot evade limits.
    pub async fn check_and_record(
        &self,
        database: &PgPool,
        normalized_email: &str,
        peer_ip: &str,
    ) -> Result<bool, LoginRateLimitError> {
        let email_digests = self.key_ring.digests("email", normalized_email);
        let ip_digests = if self.ip_limit.is_some() {
            self.key_ring.digests("ip", peer_ip)
        } else {
            Vec::new()
        };
        let mut locks = email_digests
            .iter()
            .map(|(key_id, digest)| lock_name("email", key_id, digest))
            .chain(
                ip_digests
                    .iter()
                    .map(|(key_id, digest)| lock_name("ip", key_id, digest)),
            )
            .collect::<Vec<_>>();
        locks.sort_unstable();
        locks.dedup();

        let mut transaction = database.begin().await?;
        for lock in locks {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(lock)
                .execute(&mut *transaction)
                .await?;
        }

        // One request at a time performs bounded cleanup; normal requests never
        // contend on a global cleanup lock or scan the complete event history.
        let cleanup_owner =
            sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_xact_lock(741852963)")
                .fetch_one(&mut *transaction)
                .await?;
        if cleanup_owner {
            sqlx::query(
                "WITH expired AS ( \
                    SELECT attempt_id, subject_kind, key_id \
                    FROM account_login_rate_limit_attempts \
                    WHERE created_at < NOW() - INTERVAL '15 minutes' \
                    ORDER BY created_at LIMIT 1000 \
                 ) \
                 DELETE FROM account_login_rate_limit_attempts AS attempts \
                 USING expired \
                 WHERE attempts.attempt_id = expired.attempt_id \
                   AND attempts.subject_kind = expired.subject_kind \
                   AND attempts.key_id = expired.key_id",
            )
            .execute(&mut *transaction)
            .await?;
            sqlx::query(
                "WITH expired AS ( \
                    SELECT subject_kind, key_id, digest \
                    FROM account_login_rate_limit_keys \
                    WHERE last_seen_at < NOW() - INTERVAL '15 minutes' \
                    ORDER BY last_seen_at LIMIT 1000 \
                 ) \
                 DELETE FROM account_login_rate_limit_keys AS keys \
                 USING expired \
                 WHERE keys.subject_kind = expired.subject_kind \
                   AND keys.key_id = expired.key_id \
                   AND keys.digest = expired.digest",
            )
            .execute(&mut *transaction)
            .await?;
        }

        // Serialize only first-seen identities. Existing identities are protected
        // by their per-subject locks, so ordinary login traffic stays concurrent.
        let mut has_new_key = false;
        for (kind, digests) in [("email", &email_digests), ("ip", &ip_digests)] {
            for (key_id, digest) in digests {
                let exists = sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS (SELECT 1 FROM account_login_rate_limit_keys \
                     WHERE subject_kind = $1 AND key_id = $2 AND digest = $3 \
                       AND last_seen_at >= NOW() - INTERVAL '15 minutes')",
                )
                .bind(kind)
                .bind(key_id)
                .bind(digest)
                .fetch_one(&mut *transaction)
                .await?;
                has_new_key |= !exists;
            }
        }
        if has_new_key {
            sqlx::query("SELECT pg_advisory_xact_lock(741852964)")
                .execute(&mut *transaction)
                .await?;
        }

        for (kind, digests) in [("email", &email_digests), ("ip", &ip_digests)] {
            for (key_id, digest) in digests {
                sqlx::query(
                    "INSERT INTO account_login_rate_limit_keys \
                     (subject_kind, key_id, digest, last_seen_at) \
                     VALUES ($1, $2, $3, NOW()) \
                     ON CONFLICT (subject_kind, key_id, digest) \
                     DO UPDATE SET last_seen_at = EXCLUDED.last_seen_at",
                )
                .bind(kind)
                .bind(key_id)
                .bind(digest)
                .execute(&mut *transaction)
                .await?;
            }
        }

        if has_new_key {
            let key_count = sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM account_login_rate_limit_keys \
                 WHERE last_seen_at >= NOW() - INTERVAL '15 minutes'",
            )
            .fetch_one(&mut *transaction)
            .await?;
            if key_count > MAX_ACTIVE_KEYS {
                return Err(LoginRateLimitError::CapacityExceeded);
            }
        }

        let email_hashes = email_digests
            .iter()
            .map(|entry| entry.1.clone())
            .collect::<Vec<_>>();
        let ip_hashes = ip_digests
            .iter()
            .map(|entry| entry.1.clone())
            .collect::<Vec<_>>();
        let email_count = count_attempts(&mut transaction, "email", &email_hashes).await?;
        let ip_count = count_attempts(&mut transaction, "ip", &ip_hashes).await?;
        let email_limited = email_count >= self.email_limit;
        let ip_limited = self.ip_limit.is_some_and(|limit| ip_count >= limit);
        let allowed = !email_limited && !ip_limited;
        tracing::debug!(
            email_limited,
            ip_limited,
            decision = if allowed { "allow" } else { "block" },
            "password-login rate limit evaluated"
        );

        let attempt_id = uuid::Uuid::new_v4();
        for (kind, digests) in [("email", &email_digests), ("ip", &ip_digests)] {
            for (key_id, digest) in digests {
                sqlx::query(
                    "INSERT INTO account_login_rate_limit_attempts \
                     (attempt_id, subject_kind, key_id, digest, created_at) \
                     VALUES ($1, $2, $3, $4, NOW())",
                )
                .bind(attempt_id)
                .bind(kind)
                .bind(key_id)
                .bind(digest)
                .execute(&mut *transaction)
                .await?;
            }
        }

        transaction.commit().await?;
        Ok(allowed)
    }
}

fn lock_name(kind: &str, key_id: &str, digest: &[u8]) -> String {
    use data_encoding::HEXLOWER;
    format!("{kind}:{key_id}:{}", HEXLOWER.encode(digest))
}

async fn count_attempts(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    kind: &str,
    digests: &[Vec<u8>],
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(DISTINCT attempt_id) FROM account_login_rate_limit_attempts \
         WHERE subject_kind = $1 AND digest = ANY($2) \
         AND created_at >= NOW() - INTERVAL '15 minutes'",
    )
    .bind(kind)
    .bind(digests)
    .fetch_one(&mut **transaction)
    .await
}
