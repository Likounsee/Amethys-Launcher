use amethys_account_server::{
    auth::registration::{
        register_pending_account_with_outbox, register_pending_account_with_profile_and_outbox,
        renew_initial_mfa_onboarding, resend_email_verification_with_outbox, verify_email_token,
    },
    mfa::{
        onboarding::{begin_initial_totp_enrollment, confirm_initial_totp_enrollment},
        secret::{TotpKeyRing, TotpSecretKey},
        totp::{TotpAlgorithm, TotpDigits, generate_code},
    },
};
use sqlx::{PgPool, Row, postgres::PgPoolOptions};
use std::time::{SystemTime, UNIX_EPOCH};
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
async fn registration_persists_only_keyed_code_digest_and_email_proof_is_one_time() {
    let pool = test_pool().await;
    let email = format!("registration-{}@example.test", Uuid::new_v4());
    let password = format!("Amethys registration test {}!", Uuid::new_v4());
    let key_ring = TotpKeyRing::new("test-key", [TotpSecretKey::new("test-key", [0x42; 32])])
        .expect("construct test TOTP key ring");
    let registration = register_pending_account_with_outbox(&pool, &email, &password, &key_ring)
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
        "the verification code must not be stored in plaintext"
    );

    assert!(
        register_pending_account_with_outbox(&pool, &email, &password, &key_ring,)
            .await
            .expect("duplicate registration lookup")
            .is_none(),
        "an existing address must not create another account"
    );

    let old_email_token = registration.verification_token.to_string();
    let resent = resend_email_verification_with_outbox(&pool, &email, &key_ring)
        .await
        .expect("resend email proof")
        .expect("pending account can request a replacement proof");
    assert_ne!(
        old_email_token,
        resent.verification_token.as_str(),
        "resending must rotate the bearer token"
    );
    assert!(
        verify_email_token(&pool, &email, &old_email_token, &key_ring)
            .await
            .expect("reject invalidated email proof")
            .is_none(),
        "the previous proof must be invalidated atomically"
    );

    let email_verification =
        verify_email_token(&pool, &email, resent.verification_token.as_str(), &key_ring)
            .await
            .expect("consume replacement email proof")
            .expect("the replacement proof must succeed");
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
        verify_email_token(
            &pool,
            &email,
            registration.verification_token.as_str(),
            &key_ring,
        )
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

    let renewed_onboarding = renew_initial_mfa_onboarding(&pool, &email, &password)
        .await
        .expect("renew initial MFA proof")
        .expect("verified pending account can renew its bootstrap proof");
    assert_ne!(
        email_verification.onboarding_token.as_str(),
        renewed_onboarding.onboarding_token.as_str(),
        "renewal must rotate the onboarding bearer token"
    );
    assert!(
        renew_initial_mfa_onboarding(
            &pool,
            &email,
            &format!("Amethys incorrect test {}!", Uuid::new_v4())
        )
        .await
        .expect("reject incorrect password")
        .is_none(),
        "renewal must require the pending account password"
    );

    assert!(
        begin_initial_totp_enrollment(
            &pool,
            Some(&key_ring),
            email_verification.onboarding_token.as_str(),
            "Primary authenticator",
            &email,
        )
        .await
        .is_err(),
        "the previous onboarding proof must be invalidated"
    );
    let enrollment = begin_initial_totp_enrollment(
        &pool,
        Some(&key_ring),
        renewed_onboarding.onboarding_token.as_str(),
        "Primary authenticator",
        &email,
    )
    .await
    .expect("begin first-factor onboarding");
    let (encrypted_secret, key_version) = sqlx::query_as::<_, (Vec<u8>, String)>(
        "SELECT encrypted_secret, encryption_key_version FROM totp_credentials \
         WHERE mfa_credential_id = $1",
    )
    .bind(enrollment.credential_id)
    .fetch_one(&pool)
    .await
    .expect("read encrypted TOTP seed");
    let secret = key_ring
        .decrypt(&key_version, enrollment.credential_id, &encrypted_secret)
        .expect("decrypt TOTP seed for test");
    let unix_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after Unix epoch")
        .as_secs();
    let code = generate_code(
        secret.as_slice(),
        unix_time / 30,
        TotpAlgorithm::Sha1,
        TotpDigits::Six,
    )
    .expect("generate first TOTP code");

    assert!(
        confirm_initial_totp_enrollment(
            &pool,
            &key_ring,
            renewed_onboarding.onboarding_token.as_str(),
            enrollment.credential_id,
            &code,
        )
        .await
        .expect("confirm first TOTP factor"),
        "a valid first TOTP code must activate the factor and account"
    );
    assert!(
        !confirm_initial_totp_enrollment(
            &pool,
            &key_ring,
            renewed_onboarding.onboarding_token.as_str(),
            enrollment.credential_id,
            &code,
        )
        .await
        .expect("reject consumed onboarding proof"),
        "the onboarding proof must be consumed atomically"
    );

    let active_account_status =
        sqlx::query_scalar::<_, String>("SELECT status FROM accounts WHERE id = $1")
            .bind(registration.account_id)
            .fetch_one(&pool)
            .await
            .expect("read activated account");
    let active_factor_status =
        sqlx::query_scalar::<_, String>("SELECT status FROM mfa_credentials WHERE id = $1")
            .bind(enrollment.credential_id)
            .fetch_one(&pool)
            .await
            .expect("read activated TOTP factor");
    assert_eq!(active_account_status, "active");
    assert_eq!(active_factor_status, "active");

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(registration.account_id)
        .execute(&pool)
        .await
        .expect("clean up registration fixture");
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn registration_reserves_unique_handle_and_display_name_atomically() {
    let pool = test_pool().await;
    let key_ring = TotpKeyRing::new("test-key", [TotpSecretKey::new("test-key", [0x42; 32])])
        .expect("construct test TOTP key ring");
    let email = format!("identity-{}@example.test", Uuid::new_v4());
    let duplicate_email = format!("identity-{}@example.test", Uuid::new_v4());
    let password = format!("Amethys identity test {}!", Uuid::new_v4());
    let handle = format!("u{}", Uuid::new_v4().simple().to_string()[..20].to_owned());

    let registration = register_pending_account_with_profile_and_outbox(
        &pool,
        &email,
        &password,
        "Likounsee",
        &handle,
        &key_ring,
    )
    .await
    .expect("register profile identity")
    .expect("new email creates account");

    let (display_name, stored_handle): (Option<String>, String) = sqlx::query_as(
        "SELECT a.display_name, p.handle FROM accounts a \
         JOIN account_profiles p ON p.account_id = a.id WHERE a.id = $1",
    )
    .bind(registration.account_id)
    .fetch_one(&pool)
    .await
    .expect("read registered identity");
    assert_eq!(display_name.as_deref(), Some("Likounsee"));
    assert_eq!(stored_handle, handle);

    let duplicate = register_pending_account_with_profile_and_outbox(
        &pool,
        &duplicate_email,
        &password,
        "Likounsee",
        &handle.to_ascii_uppercase(),
        &key_ring,
    )
    .await;
    assert!(matches!(
        duplicate,
        Err(amethys_account_server::auth::registration::RegistrationError::HandleTaken)
    ));

    let duplicate_account_exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM accounts WHERE email_normalized = $1)",
    )
    .bind(&duplicate_email)
    .fetch_one(&pool)
    .await
    .expect("check duplicate account rollback");
    assert!(
        !duplicate_account_exists,
        "handle collision must roll back account creation"
    );

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(registration.account_id)
        .execute(&pool)
        .await
        .expect("clean up profile identity fixture");
}
