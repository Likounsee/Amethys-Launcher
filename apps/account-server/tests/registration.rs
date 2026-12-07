use amethys_account_server::auth::registration::{register_pending_account, verify_email_token};
use sqlx::{PgPool, Row, postgres::PgPoolOptions};
use uuid::Uuid;

async fn test_pool() -> PgPool {
    let database_url = std::env::var("TEST_DATABASE_URL")
        .expect("TEST_DATABASE_URL must point to a migrated PostgreSQL test database");
    PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("connect to PostgreSQL test database")
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn registration_persists_only_token_hash_and_email_proof_is_one_time() {
    let pool = test_pool().await;
    let email = format!("registration-{}@example.test", Uuid::new_v4());
    let registration =
        register_pending_account(&pool, &email, "a sufficiently long registration password")
            .await
            .expect("create pending registration")
            .expect("new address creates an account");

    let account = sqlx::query(
        "SELECT status, email_verified_at IS NULL AS email_unverified \
         FROM accounts WHERE id = $1",
    )
    .bind(registration.account_id)
    .fetch_one(&pool)
    .await
    .expect("read pending account");
    assert_eq!(
        account
            .try_get::<String, _>("status")
            .expect("account status"),
        "pending"
    );
    assert!(
        account
            .try_get::<bool, _>("email_unverified")
            .expect("email verification state")
    );

    let stored_hash = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT token_hash FROM account_email_verification_tokens WHERE account_id = $1",
    )
    .bind(registration.account_id)
    .fetch_one(&pool)
    .await
    .expect("read verification token digest");
    assert_eq!(stored_hash.len(), 32);
    assert_ne!(
        stored_hash.as_slice(),
        registration.verification_token.as_bytes(),
        "the bearer token must not be stored in plaintext"
    );

    assert!(
        register_pending_account(&pool, &email, "a sufficiently long registration password",)
            .await
            .expect("duplicate registration lookup")
            .is_none(),
        "an existing address must not create another account"
    );

    let email_verification = verify_email_token(&pool, registration.verification_token.as_str())
        .await
        .expect("consume email proof")
        .expect("the first valid verification must succeed");
    assert!(
        email_verification.onboarding_token.starts_with("am_on_"),
        "email verification must issue a distinct MFA bootstrap token"
    );
    let onboarding_hash = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT token_hash FROM account_onboarding_tokens WHERE account_id = $1",
    )
    .bind(registration.account_id)
    .fetch_one(&pool)
    .await
    .expect("read onboarding token digest");
    assert_eq!(onboarding_hash.len(), 32);
    assert_ne!(
        onboarding_hash.as_slice(),
        email_verification.onboarding_token.as_bytes(),
        "the onboarding bearer token must not be stored in plaintext"
    );
    assert!(
        verify_email_token(&pool, registration.verification_token.as_str())
            .await
            .expect("reject consumed email proof")
            .is_none(),
        "a verification token must be one-time"
    );

    let verified = sqlx::query(
        "SELECT status, email_verified_at IS NOT NULL AS email_verified \
         FROM accounts WHERE id = $1",
    )
    .bind(registration.account_id)
    .fetch_one(&pool)
    .await
    .expect("read verified account");
    assert_eq!(
        verified
            .try_get::<String, _>("status")
            .expect("account status"),
        "pending",
        "email proof alone must not activate an account before initial MFA setup"
    );
    assert!(
        verified
            .try_get::<bool, _>("email_verified")
            .expect("email verification state")
    );

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(registration.account_id)
        .execute(&pool)
        .await
        .expect("clean up registration fixture");
}
