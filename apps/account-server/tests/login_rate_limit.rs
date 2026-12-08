use std::sync::Arc;

use amethys_account_server::auth::login_rate_limit::{LoginAttemptLimiter, LoginRateLimitKeyRing};
use sqlx::{PgPool, postgres::PgPoolOptions};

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
            .unwrap()
    );
    assert!(
        !ip_limited
            .check_and_record(&pool_b, &second_email, isolated_ip)
            .await
            .unwrap()
    );

    // Stored values are fixed-size HMAC digests, not the supplied identifiers.
    let stored = sqlx::query_as::<_, (Vec<u8>,)>(
        "SELECT digest FROM account_login_rate_limit_keys WHERE subject_kind = 'email'",
    )
    .fetch_all(&pool_a)
    .await
    .expect("read rate-limit key digests");
    assert!(stored.iter().all(|(digest,)| digest.len() == 32));
    assert!(
        stored
            .iter()
            .all(|(digest,)| digest.as_slice() != email.as_bytes()),
        "email must never be stored as a rate-limit key"
    );

    // Once the sliding window expires, the old attempts no longer block login.
    sqlx::query(
        "UPDATE account_login_rate_limit_attempts \
         SET created_at = NOW() - INTERVAL '16 minutes' \
         WHERE digest IN (SELECT digest FROM account_login_rate_limit_keys WHERE subject_kind = 'email')",
    )
    .execute(&pool_a)
    .await
    .expect("expire test attempts");
    assert!(
        rotating_instance
            .check_and_record(&pool_b, &email, ip)
            .await
            .expect("record after window expiration")
    );
}
