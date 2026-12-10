use std::sync::Arc;

use amethys_account_server::auth::login_rate_limit::{LoginAttemptLimiter, LoginRateLimitKeyRing};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use sqlx::{PgPool, postgres::PgPoolOptions};

type HmacSha256 = Hmac<Sha256>;

async fn test_pool() -> PgPool {
    let database_url = std::env::var("TEST_DATABASE_URL")
        .expect("TEST_DATABASE_URL must point to a migrated PostgreSQL test database");
    PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("connect to PostgreSQL test database")
}

fn key_ring(entries: &[(&str, u8)], active: &str) -> Arc<LoginRateLimitKeyRing> {
    Arc::new(
        LoginRateLimitKeyRing::new(
            active,
            entries
                .iter()
                .map(|(id, byte)| ((*id).to_owned(), [*byte; 32])),
        )
        .expect("valid login rate-limit key ring"),
    )
}

fn expected_digest(key_byte: u8, subject_kind: &str, value: &str) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(&[key_byte; 32]).expect("valid HMAC key");
    mac.update(b"amethys-account-password-login-v1\0");
    mac.update(subject_kind.as_bytes());
    mac.update(b"\0");
    mac.update(value.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

#[test]
fn hmac_key_ring_rejects_more_than_three_overlapping_versions() {
    let keys = (1_u8..=4).map(|version| (format!("key-v{version}"), [version; 32]));
    let result = LoginRateLimitKeyRing::new("key-v4", keys);
    assert!(matches!(
        result,
        Err(
            amethys_account_server::auth::login_rate_limit::LoginRateLimitKeyRingError::TooManyKeys
        )
    ));
}

#[tokio::test]
async fn password_login_limiter_fails_closed_when_database_pool_is_closed() {
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1:5432/unused")
        .expect("valid lazy PostgreSQL URL");
    pool.close().await;

    let limiter = LoginAttemptLimiter::new(key_ring(&[("key-v1", 0x11)], "key-v1"), 8, 60);
    let result = limiter
        .check_and_record(&pool, "offline@example.test", "192.0.2.10")
        .await;

    assert!(
        result.is_err(),
        "a closed shared store must return an error, never allow a local fallback"
    );
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn password_login_limits_are_shared_atomic_and_rotation_safe() {
    let pool_a = test_pool().await;
    let pool_b = test_pool().await;
    let email = format!("rate-limit-{}@example.test", uuid::Uuid::new_v4());
    let ip = "198.51.100.77";

    // During rotation, both key versions are used for reads and writes. This
    // preserves the old counter while new instances start using key-v2.
    let old_instance = LoginAttemptLimiter::new(key_ring(&[("key-v1", 0x11)], "key-v1"), 8, 60);
    for _ in 0..7 {
        assert!(
            old_instance
                .check_and_record(&pool_a, &email, ip)
                .await
                .expect("record first seven attempts")
        );
    }

    let rotating_instance = LoginAttemptLimiter::new(
        key_ring(&[("key-v1", 0x11), ("key-v2", 0x22)], "key-v2"),
        8,
        60,
    );
    let (left, right) = tokio::join!(
        rotating_instance.check_and_record(&pool_a, &email, ip),
        rotating_instance.check_and_record(&pool_b, &email, ip),
    );
    let outcomes = [
        left.expect("first concurrent database request"),
        right.expect("second concurrent database request"),
    ];
    assert_eq!(
        outcomes.iter().filter(|allowed| **allowed).count(),
        1,
        "only one request may consume the eighth shared slot"
    );
    assert_eq!(
        outcomes.iter().filter(|allowed| !**allowed).count(),
        1,
        "the other independent pool must observe the account-wide limit"
    );

    // A separate email from the same IP proves that the IP threshold is
    // independent from the per-email threshold.
    let ip_limited = LoginAttemptLimiter::new(key_ring(&[("key-v2", 0x22)], "key-v2"), 8, 1);
    let isolated_ip = "198.51.100.78";
    let first_email = format!("first-{}@example.test", uuid::Uuid::new_v4());
    let second_email = format!("second-{}@example.test", uuid::Uuid::new_v4());
    assert!(
        ip_limited
            .check_and_record(&pool_a, &first_email, isolated_ip)
            .await
            .expect("record first IP-scoped attempt")
    );
    assert!(
        !ip_limited
            .check_and_record(&pool_b, &second_email, isolated_ip)
            .await
            .expect("enforce IP-scoped limit")
    );

    // Behind a reverse proxy, the TCP peer is shared by every user. A zero IP
    // limit disables that misleading global bucket while preserving per-email
    // protection; the ingress/WAF remains responsible for client-IP limits.
    let no_proxy_ip_bucket =
        LoginAttemptLimiter::new(key_ring(&[("key-v2", 0x22)], "key-v2"), 8, 0);
    let proxy_peer = "203.0.113.200";
    let proxy_email_a = format!("proxy-a-{}@example.test", uuid::Uuid::new_v4());
    let proxy_email_b = format!("proxy-b-{}@example.test", uuid::Uuid::new_v4());
    assert!(
        no_proxy_ip_bucket
            .check_and_record(&pool_a, &proxy_email_a, proxy_peer)
            .await
            .expect("first user behind proxy is allowed")
    );
    assert!(
        no_proxy_ip_bucket
            .check_and_record(&pool_b, &proxy_email_b, proxy_peer)
            .await
            .expect("second user behind same proxy is not globally throttled")
    );
    let proxy_ip_digest = expected_digest(0x22, "ip", proxy_peer);
    let proxy_ip_was_persisted = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM account_login_rate_limit_keys WHERE subject_kind = 'ip' AND digest = $1)",
    )
    .bind(&proxy_ip_digest)
    .fetch_one(&pool_a)
    .await
    .expect("check disabled proxy IP dimension");
    assert!(
        !proxy_ip_was_persisted,
        "disabled IP dimensions must not be stored"
    );

    // Verify the exact persisted values are HMACs under both rotation keys.
    let email_digests = vec![
        expected_digest(0x11, "email", &email),
        expected_digest(0x22, "email", &email),
    ];
    let stored = sqlx::query_scalar::<_, Vec<u8>>(
        r#"SELECT digest FROM account_login_rate_limit_keys
           WHERE subject_kind = 'email' AND digest = ANY($1)"#,
    )
    .bind(&email_digests)
    .fetch_all(&pool_a)
    .await
    .expect("read test email digests");
    assert_eq!(stored.len(), 2);
    assert!(
        email_digests
            .iter()
            .all(|expected| stored.contains(expected)),
        "only keyed HMAC digests for the supplied email should be persisted"
    );
    assert!(stored.iter().all(|digest| digest.len() == 32));

    // Expire only this test identity's email events; never mutate other tests'
    // or users' counters in a shared PostgreSQL database.
    sqlx::query(
        r#"UPDATE account_login_rate_limit_attempts
           SET created_at = NOW() - INTERVAL '16 minutes'
           WHERE subject_kind = 'email' AND digest = ANY($1)"#,
    )
    .bind(&email_digests)
    .execute(&pool_a)
    .await
    .expect("expire only this test email's attempts");
    assert!(
        rotating_instance
            .check_and_record(&pool_b, &email, ip)
            .await
            .expect("record after window expiration")
    );

    // A normal request performs bounded cleanup of expired attempt and key rows.
    let expired_attempt_id = uuid::Uuid::new_v4();
    let expired_digest = vec![0xA5_u8; 32];
    sqlx::query(
        r#"INSERT INTO account_login_rate_limit_keys
           (subject_kind, key_id, digest, last_seen_at)
           VALUES ('email', 'expired-test-key', $1, NOW() - INTERVAL '16 minutes')"#,
    )
    .bind(&expired_digest)
    .execute(&pool_a)
    .await
    .expect("insert expired limiter key");
    sqlx::query(
        r#"INSERT INTO account_login_rate_limit_attempts
           (attempt_id, subject_kind, key_id, digest, created_at)
           VALUES ($1, 'email', 'expired-test-key', $2, NOW() - INTERVAL '16 minutes')"#,
    )
    .bind(expired_attempt_id)
    .bind(&expired_digest)
    .execute(&pool_a)
    .await
    .expect("insert expired limiter attempt");

    let cleanup_email = format!("cleanup-{}@example.test", uuid::Uuid::new_v4());
    let cleanup_ip = "198.51.100.79";
    assert!(
        rotating_instance
            .check_and_record(&pool_a, &cleanup_email, cleanup_ip)
            .await
            .expect("new request triggers expired-row cleanup")
    );
    let expired_rows_remain = sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS (
             SELECT 1 FROM account_login_rate_limit_attempts
             WHERE attempt_id = $1 AND subject_kind = 'email'
           ) OR EXISTS (
             SELECT 1 FROM account_login_rate_limit_keys
             WHERE subject_kind = 'email' AND key_id = 'expired-test-key' AND digest = $2
           )"#,
    )
    .bind(expired_attempt_id)
    .bind(&expired_digest)
    .fetch_one(&pool_a)
    .await
    .expect("check expired limiter cleanup");
    assert!(!expired_rows_remain, "expired limiter rows must be deleted");

    // Remove only this test's rows, including both HMAC versions and the
    // separate IP-limit scenario.
    let ip_digests = vec![
        expected_digest(0x11, "ip", ip),
        expected_digest(0x22, "ip", ip),
        expected_digest(0x22, "ip", isolated_ip),
        expected_digest(0x11, "ip", cleanup_ip),
        expected_digest(0x22, "ip", cleanup_ip),
    ];
    let extra_email_digests = vec![
        expected_digest(0x22, "email", &first_email),
        expected_digest(0x22, "email", &second_email),
        expected_digest(0x11, "email", &cleanup_email),
        expected_digest(0x22, "email", &cleanup_email),
        expected_digest(0x22, "email", &proxy_email_a),
        expected_digest(0x22, "email", &proxy_email_b),
    ];
    for (kind, digests) in [
        ("email", email_digests),
        ("email", extra_email_digests),
        ("ip", ip_digests),
    ] {
        sqlx::query(
            r#"DELETE FROM account_login_rate_limit_attempts
               WHERE subject_kind = $1 AND digest = ANY($2)"#,
        )
        .bind(kind)
        .bind(&digests)
        .execute(&pool_a)
        .await
        .expect("delete test rate-limit attempts");
        sqlx::query(
            r#"DELETE FROM account_login_rate_limit_keys
               WHERE subject_kind = $1 AND digest = ANY($2)"#,
        )
        .bind(kind)
        .bind(&digests)
        .execute(&pool_a)
        .await
        .expect("delete test rate-limit keys");
    }
}
