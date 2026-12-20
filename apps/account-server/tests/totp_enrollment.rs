use std::time::{SystemTime, UNIX_EPOCH};

use amethys_account_server::{
    auth::{
        login_challenge::{
            PreAuthChallenge, RecoveryLoginSubmission, TotpLoginSubmission,
            begin_totp_login_challenge, list_login_totp_factors, verify_recovery_login_challenge,
            verify_totp_login_challenge,
        },
        password::{PasswordError, change_password, set_initial_password, verify_login_password},
        password_reset::{request_password_reset, reset_password},
        session::{
            SessionError, authenticate_access_token, list_active_sessions,
            reauthenticate_session_with_totp, revoke_current_session, revoke_other_sessions,
            revoke_session, rotate_refresh_token_idempotent,
        },
    },
    mfa::{
        enrollment::{begin_totp_enrollment, confirm_totp_enrollment},
        recovery_codes::{RecoveryCodeError, consume_recovery_code, generate_recovery_codes},
        revocation::{TotpRevocationError, revoke_totp_factor},
        secret::{TotpKeyRing, TotpSecretKey},
        totp::{TotpAlgorithm, TotpDigits, generate_code},
        verification::verify_active_totp,
    },
};
use data_encoding::BASE32_NOPAD;
use sha2::{Digest, Sha256};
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

async fn create_active_account(pool: &PgPool) -> Uuid {
    let account_id = Uuid::new_v4();
    let email = format!("{account_id}@example.test");
    sqlx::query("INSERT INTO accounts (id, email_normalized, status) VALUES ($1, $2, 'active')")
        .bind(account_id)
        .bind(email)
        .execute(pool)
        .await
        .expect("create active test account");
    account_id
}

fn test_password() -> String {
    format!("Amethys integration test {}!", Uuid::new_v4())
}

fn test_key_ring() -> TotpKeyRing {
    TotpKeyRing::new("test-v1", [TotpSecretKey::new("test-v1", [0x42; 32])])
        .expect("valid test key ring")
}

fn recent_reauthentication_time() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after Unix epoch")
            .as_secs(),
    )
    .expect("current Unix timestamp fits in BIGINT")
}

fn provisioning_secret(uri: &str) -> &str {
    uri.split_once("?secret=")
        .and_then(|(_, parameters)| parameters.split('&').next())
        .expect("provisioning URI contains secret")
}

fn totp_login_submission<'a>(
    challenge: &'a PreAuthChallenge,
    _account_id: Uuid,
    factor_id: Uuid,
    submitted_code: &'a str,
    device_name: Option<&'a str>,
) -> TotpLoginSubmission<'a> {
    TotpLoginSubmission {
        challenge_id: challenge.challenge_id,
        pre_auth_session_id: challenge.pre_auth_session_id,
        pre_auth_token: challenge.pre_auth_token.as_str(),
        factor_id,
        submitted_code,
        device_name,
    }
}

fn next_totp_code(secret: &[u8]) -> String {
    let unix_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after Unix epoch")
        .as_secs();
    generate_code(
        secret,
        unix_time / 30 + 1,
        TotpAlgorithm::Sha1,
        TotpDigits::Six,
    )
    .expect("generate next-step TOTP code")
}

async fn next_unused_totp_code(pool: &PgPool, factor_id: Uuid, secret: &[u8]) -> String {
    let last_used_step = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT last_accepted_step FROM totp_credentials WHERE mfa_credential_id = $1",
    )
    .bind(factor_id)
    .fetch_one(pool)
    .await
    .expect("read last consumed TOTP step");
    let target_step = last_used_step.map_or_else(
        || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock after Unix epoch")
                .as_secs()
                / 30
        },
        |step| u64::try_from(step + 1).expect("next TOTP step is non-negative"),
    );

    loop {
        let current_step = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after Unix epoch")
            .as_secs()
            / 30;
        if current_step >= target_step {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    generate_code(secret, target_step, TotpAlgorithm::Sha1, TotpDigits::Six)
        .expect("generate unused TOTP code")
}

async fn begin_password_login_challenge(
    pool: &PgPool,
    account_id: Uuid,
    password: &str,
) -> PreAuthChallenge {
    let email = format!("{account_id}@example.test");
    let password_authentication = verify_login_password(pool, &email, password)
        .await
        .expect("verify login password")
        .expect("valid password yields a login proof");
    begin_totp_login_challenge(pool, password_authentication)
        .await
        .expect("begin MFA login challenge")
}

async fn create_session_with_totp(
    pool: &PgPool,
    key_ring: &TotpKeyRing,
    account_id: Uuid,
    password: &str,
    factor_id: Uuid,
    secret: &[u8],
    device_name: Option<&str>,
) -> amethys_account_server::auth::session::SessionTokens {
    let challenge = begin_password_login_challenge(pool, account_id, password).await;
    let code = next_unused_totp_code(pool, factor_id, secret).await;
    verify_totp_login_challenge(
        pool,
        key_ring,
        totp_login_submission(&challenge, account_id, factor_id, &code, device_name),
    )
    .await
    .expect("complete MFA login")
    .expect("valid MFA challenge creates a session")
}

fn current_totp_code(secret_base32: &str) -> String {
    let secret = BASE32_NOPAD
        .decode(secret_base32.as_bytes())
        .expect("decode provisioning seed");
    let unix_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after Unix epoch")
        .as_secs();
    generate_code(
        &secret,
        unix_time / 30,
        TotpAlgorithm::Sha1,
        TotpDigits::Six,
    )
    .expect("generate test TOTP code")
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn recovery_login_consumes_code_and_challenge_with_session_atomically() {
    let pool = test_pool().await;
    let account_id = create_active_account(&pool).await;
    let password = test_password();
    set_initial_password(&pool, account_id, password.as_str())
        .await
        .expect("set recovery login password");

    let factor_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO mfa_credentials \
         (id, account_id, kind, display_name, status, verified_at) \
         VALUES ($1, $2, 'totp', 'Recovery login factor', 'active', NOW())",
    )
    .bind(factor_id)
    .bind(account_id)
    .execute(&pool)
    .await
    .expect("create active TOTP factor");

    let recovery_codes = generate_recovery_codes(&pool, account_id, recent_reauthentication_time())
        .await
        .expect("generate one-time recovery codes");
    let recovery_code = recovery_codes[0].to_string();
    let challenge = begin_password_login_challenge(&pool, account_id, password.as_str()).await;
    let recovery_challenge = challenge
        .recovery_challenge
        .expect("login response includes a recovery challenge");

    let tokens = verify_recovery_login_challenge(
        &pool,
        RecoveryLoginSubmission {
            challenge_id: recovery_challenge.challenge_id,
            pre_auth_session_id: recovery_challenge.pre_auth_session_id,
            pre_auth_token: challenge.pre_auth_token.as_str(),
            submitted_code: &recovery_code,
            device_name: Some("Recovery test desktop"),
        },
    )
    .await
    .expect("verify recovery login")
    .expect("valid recovery code creates a session");

    assert!(
        authenticate_access_token(&pool, tokens.access_token.as_str())
            .await
            .expect("authenticate recovery-created session")
            .is_some()
    );
    assert!(
        !consume_recovery_code(&pool, account_id, &recovery_code)
            .await
            .expect("check recovery code replay"),
        "a code used to create a session must already be consumed"
    );

    let pending_sibling_challenges = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM mfa_challenges \
         WHERE account_id = $1 AND pre_auth_session_id = $2 \
           AND purpose = 'login' AND consumed_at IS NULL",
    )
    .bind(account_id)
    .bind(challenge.pre_auth_session_id)
    .fetch_one(&pool)
    .await
    .expect("check sibling challenge invalidation");
    assert_eq!(
        pending_sibling_challenges, 0,
        "using a recovery code must invalidate the sibling TOTP challenge"
    );
    assert!(
        verify_recovery_login_challenge(
            &pool,
            RecoveryLoginSubmission {
                challenge_id: recovery_challenge.challenge_id,
                pre_auth_session_id: recovery_challenge.pre_auth_session_id,
                pre_auth_token: challenge.pre_auth_token.as_str(),
                submitted_code: &recovery_code,
                device_name: None,
            },
        )
        .await
        .expect("check challenge replay")
        .is_none(),
        "a consumed recovery challenge cannot create another session"
    );

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("delete recovery login test account");
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn enrollment_is_encrypted_expires_and_activates_once_under_concurrency() {
    let pool = test_pool().await;
    let account_id = create_active_account(&pool).await;
    let login_password = test_password();
    set_initial_password(&pool, account_id, login_password.as_str())
        .await
        .expect("set integration login password");
    let key_ring = test_key_ring();

    let stale_reauthentication = begin_totp_enrollment(
        &pool,
        Some(&key_ring),
        account_id,
        recent_reauthentication_time() - 301,
        "Stale authenticator",
        "stale@example.test",
    )
    .await;
    assert!(matches!(
        stale_reauthentication,
        Err(amethys_account_server::mfa::enrollment::EnrollmentError::RecentAuthenticationRequired)
    ));

    let enrollment = begin_totp_enrollment(
        &pool,
        Some(&key_ring),
        account_id,
        recent_reauthentication_time(),
        "Desktop authenticator",
        "player@example.test",
    )
    .await
    .expect("begin TOTP enrollment");

    assert!(
        enrollment
            .otpauth_uri()
            .starts_with("otpauth://totp/Amethys:")
    );
    let now = recent_reauthentication_time();
    assert!((now + 295..=now + 300).contains(&enrollment.expires_at_unix));

    let secret_base32 = provisioning_secret(enrollment.otpauth_uri());
    let secret = BASE32_NOPAD
        .decode(secret_base32.as_bytes())
        .expect("decode provisioning secret");

    let encrypted_secret = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT encrypted_secret FROM totp_credentials WHERE mfa_credential_id = $1",
    )
    .bind(enrollment.credential_id)
    .fetch_one(&pool)
    .await
    .expect("read encrypted TOTP seed");
    assert!(
        !encrypted_secret
            .windows(secret.len())
            .any(|window| window == secret.as_slice())
    );

    let code = current_totp_code(secret_base32);
    let (first, second) = tokio::join!(
        confirm_totp_enrollment(
            &pool,
            &key_ring,
            account_id,
            enrollment.credential_id,
            &code,
        ),
        confirm_totp_enrollment(
            &pool,
            &key_ring,
            account_id,
            enrollment.credential_id,
            &code,
        )
    );
    let accepted = u8::from(first.expect("first confirmation"))
        + u8::from(second.expect("second confirmation"));
    assert_eq!(accepted, 1, "concurrent confirmations must activate once");

    let status =
        sqlx::query_scalar::<_, String>("SELECT status FROM mfa_credentials WHERE id = $1")
            .bind(enrollment.credential_id)
            .fetch_one(&pool)
            .await
            .expect("read factor status");
    assert_eq!(status, "active");

    let next_code = next_totp_code(&secret);
    let (first_verification, second_verification) = tokio::join!(
        verify_active_totp(
            &pool,
            &key_ring,
            account_id,
            enrollment.credential_id,
            &next_code,
        ),
        verify_active_totp(
            &pool,
            &key_ring,
            account_id,
            enrollment.credential_id,
            &next_code,
        )
    );
    let accepted_verifications = u8::from(first_verification.expect("first verification"))
        + u8::from(second_verification.expect("second verification"));
    assert_eq!(
        accepted_verifications, 1,
        "concurrent TOTP verification must accept a time step only once"
    );
    assert!(
        !verify_active_totp(
            &pool,
            &key_ring,
            account_id,
            enrollment.credential_id,
            &next_code,
        )
        .await
        .expect("replayed code is rejected")
    );
    assert!(
        !verify_active_totp(
            &pool,
            &key_ring,
            Uuid::new_v4(),
            enrollment.credential_id,
            &next_code,
        )
        .await
        .expect("cross-account verification is rejected")
    );

    let stale_recovery_regeneration =
        generate_recovery_codes(&pool, account_id, recent_reauthentication_time() - 301).await;
    assert!(matches!(
        stale_recovery_regeneration,
        Err(RecoveryCodeError::RecentAuthenticationRequired)
    ));

    let recovery_codes = generate_recovery_codes(&pool, account_id, recent_reauthentication_time())
        .await
        .expect("generate one-time recovery codes");
    assert_eq!(recovery_codes.len(), 10);
    assert!(recovery_codes.iter().all(|code| code.len() == 26));

    let stored_recovery_hashes = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT code_hash FROM mfa_recovery_codes WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_all(&pool)
    .await
    .expect("read recovery-code hashes");
    assert_eq!(stored_recovery_hashes.len(), 10);
    assert!(
        stored_recovery_hashes
            .iter()
            .all(|stored| stored.len() == 49)
    );

    let consumed_code = recovery_codes[0].as_str();
    let (first_recovery_use, second_recovery_use) = tokio::join!(
        consume_recovery_code(&pool, account_id, consumed_code),
        consume_recovery_code(&pool, account_id, consumed_code)
    );
    let accepted_recovery_uses = u8::from(first_recovery_use.expect("first recovery use"))
        + u8::from(second_recovery_use.expect("second recovery use"));
    assert_eq!(
        accepted_recovery_uses, 1,
        "concurrent recovery-code consumption must succeed only once"
    );
    assert!(
        !consume_recovery_code(&pool, account_id, consumed_code)
            .await
            .expect("reject consumed recovery code")
    );

    let old_unused_code = recovery_codes[1].as_str();
    let regenerated_codes =
        generate_recovery_codes(&pool, account_id, recent_reauthentication_time())
            .await
            .expect("regenerate and replace recovery codes");
    assert_eq!(regenerated_codes.len(), 10);
    assert!(
        !consume_recovery_code(&pool, account_id, old_unused_code)
            .await
            .expect("reject invalidated recovery code")
    );
    assert!(
        consume_recovery_code(&pool, account_id, regenerated_codes[0].as_str())
            .await
            .expect("consume replacement recovery code")
    );

    let last_factor_revoke = revoke_totp_factor(
        &pool,
        account_id,
        enrollment.credential_id,
        recent_reauthentication_time(),
    )
    .await;
    assert!(matches!(
        last_factor_revoke,
        Err(TotpRevocationError::LastActiveFactorRequired)
    ));

    let second_enrollment = begin_totp_enrollment(
        &pool,
        Some(&key_ring),
        account_id,
        recent_reauthentication_time(),
        "Backup authenticator",
        "backup@example.test",
    )
    .await
    .expect("begin second TOTP enrollment");
    let second_secret_base32 = provisioning_secret(second_enrollment.otpauth_uri());
    let second_secret = BASE32_NOPAD
        .decode(second_secret_base32.as_bytes())
        .expect("decode second provisioning secret");
    let second_initial_code = current_totp_code(second_secret_base32);
    assert!(
        confirm_totp_enrollment(
            &pool,
            &key_ring,
            account_id,
            second_enrollment.credential_id,
            &second_initial_code,
        )
        .await
        .expect("activate second TOTP factor")
    );

    let login_challenge =
        begin_password_login_challenge(&pool, account_id, login_password.as_str()).await;
    let login_factors = list_login_totp_factors(
        &pool,
        login_challenge.challenge_id,
        login_challenge.pre_auth_session_id,
        login_challenge.pre_auth_token.as_str(),
    )
    .await
    .expect("list TOTP factors for the live login challenge");
    assert!(
        login_factors
            .iter()
            .any(|factor| factor.id == second_enrollment.credential_id)
    );
    assert!(
        list_login_totp_factors(
            &pool,
            login_challenge.challenge_id,
            login_challenge.pre_auth_session_id,
            "am_pa_invalid",
        )
        .await
        .expect("reject invalid pre-auth token")
        .is_empty()
    );

    let stored_challenge_hash =
        sqlx::query_scalar::<_, Vec<u8>>("SELECT challenge_hash FROM mfa_challenges WHERE id = $1")
            .bind(login_challenge.challenge_id)
            .fetch_one(&pool)
            .await
            .expect("read pre-authentication challenge digest");
    assert_eq!(stored_challenge_hash.len(), 32);
    assert_ne!(
        stored_challenge_hash.as_slice(),
        login_challenge.pre_auth_token.as_bytes(),
        "the pre-authentication token must never be stored in plaintext"
    );

    assert!(
        verify_totp_login_challenge(
            &pool,
            &key_ring,
            totp_login_submission(
                &login_challenge,
                account_id,
                second_enrollment.credential_id,
                "not-a-code",
                Some("Primary desktop"),
            ),
        )
        .await
        .expect("reject malformed challenge code")
        .is_none()
    );
    let failed_attempts =
        sqlx::query_scalar::<_, i16>("SELECT attempts FROM mfa_challenges WHERE id = $1")
            .bind(login_challenge.challenge_id)
            .fetch_one(&pool)
            .await
            .expect("read failed challenge attempts");
    assert_eq!(failed_attempts, 1);

    let login_code = next_totp_code(&second_secret);
    let first_session = verify_totp_login_challenge(
        &pool,
        &key_ring,
        totp_login_submission(
            &login_challenge,
            account_id,
            second_enrollment.credential_id,
            &login_code,
            Some("Primary desktop"),
        ),
    )
    .await
    .expect("verify MFA login challenge")
    .expect("successful MFA challenge creates a session");
    assert!(
        verify_totp_login_challenge(
            &pool,
            &key_ring,
            totp_login_submission(
                &login_challenge,
                account_id,
                second_enrollment.credential_id,
                &login_code,
                Some("Primary desktop"),
            ),
        )
        .await
        .expect("reject reused login challenge")
        .is_none()
    );

    let exhausted_challenge =
        begin_password_login_challenge(&pool, account_id, login_password.as_str()).await;
    for _ in 0..5 {
        assert!(
            verify_totp_login_challenge(
                &pool,
                &key_ring,
                totp_login_submission(
                    &exhausted_challenge,
                    account_id,
                    second_enrollment.credential_id,
                    "not-a-code",
                    Some("Primary desktop"),
                ),
            )
            .await
            .expect("reject invalid challenge attempt")
            .is_none()
        );
    }
    let exhausted_state = sqlx::query(
        "SELECT attempts, consumed_at IS NOT NULL AS consumed \
         FROM mfa_challenges WHERE id = $1",
    )
    .bind(exhausted_challenge.challenge_id)
    .fetch_one(&pool)
    .await
    .expect("read exhausted challenge");
    assert_eq!(
        exhausted_state
            .try_get::<i16, _>("attempts")
            .expect("attempt count"),
        5
    );
    assert!(
        exhausted_state
            .try_get::<bool, _>("consumed")
            .expect("consumed state")
    );
    let first_identity = authenticate_access_token(&pool, first_session.access_token.as_str())
        .await
        .expect("authenticate initial access token")
        .expect("initial access token is valid");
    assert!(
        first_identity.mfa_authenticated_at_unix >= recent_reauthentication_time() - 5,
        "session must retain the trusted MFA authentication time"
    );

    let first_request_id = first_session.refresh_request_id;
    let second_request_id = Uuid::new_v4();
    let (first_rotation, second_rotation) = tokio::join!(
        rotate_refresh_token_idempotent(
            &pool,
            &key_ring,
            first_session.refresh_token.as_str(),
            first_request_id,
        ),
        rotate_refresh_token_idempotent(
            &pool,
            &key_ring,
            first_session.refresh_token.as_str(),
            second_request_id,
        )
    );
    let rotated_session = match (first_rotation, second_rotation) {
        (Ok(tokens), Err(SessionError::RefreshTokenReuseDetected))
        | (Err(SessionError::RefreshTokenReuseDetected), Ok(tokens)) => tokens,
        _ => panic!("concurrent refresh reuse must rotate once and revoke the session"),
    };
    assert_eq!(rotated_session.session_id, first_session.session_id);
    assert_eq!(
        rotated_session.refresh_expires_at_unix, first_session.refresh_expires_at_unix,
        "refresh rotation must not extend the absolute 30-day session lifetime"
    );
    assert!(
        authenticate_access_token(&pool, first_session.access_token.as_str())
            .await
            .expect("old access token check")
            .is_none(),
        "rotation must invalidate the previous access token"
    );
    assert!(
        authenticate_access_token(&pool, rotated_session.access_token.as_str())
            .await
            .expect("access token after concurrent refresh reuse")
            .is_none(),
        "concurrent refresh-token reuse must revoke the newly rotated session"
    );

    let current_session = create_session_with_totp(
        &pool,
        &key_ring,
        account_id,
        login_password.as_str(),
        enrollment.credential_id,
        &secret,
        Some("Current desktop"),
    )
    .await;
    let other_session = create_session_with_totp(
        &pool,
        &key_ring,
        account_id,
        login_password.as_str(),
        second_enrollment.credential_id,
        &second_secret,
        Some("Other desktop"),
    )
    .await;

    let current_identity = authenticate_access_token(&pool, current_session.access_token.as_str())
        .await
        .expect("authenticate current session")
        .expect("current session is active");
    let current_session = rotate_refresh_token_idempotent(
        &pool,
        &key_ring,
        current_session.refresh_token.as_str(),
        current_session.refresh_request_id,
    )
    .await
    .expect("rotate current session refresh token");
    let refreshed_identity =
        authenticate_access_token(&pool, current_session.access_token.as_str())
            .await
            .expect("authenticate refreshed current session")
            .expect("refreshed current session is active");
    assert_eq!(
        refreshed_identity.mfa_authenticated_at_unix, current_identity.mfa_authenticated_at_unix,
        "refresh must not count as a new MFA authentication"
    );

    let active_sessions = list_active_sessions(&pool, account_id, current_session.session_id)
        .await
        .expect("list active device sessions");
    assert_eq!(active_sessions.len(), 2);
    assert!(
        active_sessions
            .iter()
            .any(|session| session.session_id == current_session.session_id && session.is_current)
    );
    assert!(
        active_sessions
            .iter()
            .any(|session| session.session_id == other_session.session_id && !session.is_current)
    );

    assert_eq!(
        revoke_other_sessions(&pool, account_id, current_session.session_id)
            .await
            .expect("revoke other sessions"),
        1
    );
    assert!(
        authenticate_access_token(&pool, other_session.access_token.as_str())
            .await
            .expect("other session access check")
            .is_none()
    );
    assert!(
        authenticate_access_token(&pool, current_session.access_token.as_str())
            .await
            .expect("current session access check")
            .is_some()
    );

    assert!(
        revoke_session(
            &pool,
            account_id,
            current_session.session_id,
            current_session.session_id,
        )
        .await
        .expect("revoke current session")
    );
    assert!(
        authenticate_access_token(&pool, current_session.access_token.as_str())
            .await
            .expect("revoked session access check")
            .is_none()
    );

    let active_session_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM account_sessions WHERE account_id = $1 AND revoked_at IS NULL",
    )
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("count active account sessions");
    assert_eq!(active_session_count, 0);

    let session_audit_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM account_session_security_events WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("count session security events");
    assert_eq!(session_audit_count, 8);

    assert!(
        revoke_totp_factor(
            &pool,
            account_id,
            enrollment.credential_id,
            recent_reauthentication_time(),
        )
        .await
        .expect("revoke one factor while another remains active")
    );
    let revoked_status =
        sqlx::query_scalar::<_, String>("SELECT status FROM mfa_credentials WHERE id = $1")
            .bind(enrollment.credential_id)
            .fetch_one(&pool)
            .await
            .expect("read revoked factor status");
    assert_eq!(revoked_status, "revoked");
    let revoked_secret_rows = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM totp_credentials WHERE mfa_credential_id = $1",
    )
    .bind(enrollment.credential_id)
    .fetch_one(&pool)
    .await
    .expect("count revoked TOTP secret rows");
    assert_eq!(revoked_secret_rows, 0);

    let remaining_factor_status =
        sqlx::query_scalar::<_, String>("SELECT status FROM mfa_credentials WHERE id = $1")
            .bind(second_enrollment.credential_id)
            .fetch_one(&pool)
            .await
            .expect("read remaining factor status");
    assert_eq!(remaining_factor_status, "active");

    let expiry_is_cleared = sqlx::query_scalar::<_, bool>(
        "SELECT enrollment_expires_at IS NULL FROM mfa_credentials WHERE id = $1",
    )
    .bind(enrollment.credential_id)
    .fetch_one(&pool)
    .await
    .expect("read enrollment expiry");
    assert!(expiry_is_cleared);

    let audit_events = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM security_events WHERE account_id = $1 \
         AND event_type IN ('mfa.totp.enrollment_started', 'mfa.totp.enrollment_activated', 'mfa.totp.revoked', 'mfa.recovery_codes.regenerated', 'mfa.recovery_code.consumed')",
    )
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("read TOTP security audit events");
    assert_eq!(audit_events, 9);

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("delete test account");
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn refresh_rotation_rolls_back_atomically_and_replay_revokes_the_session() {
    let pool = test_pool().await;
    let account_id = create_active_account(&pool).await;
    let password = test_password();
    set_initial_password(&pool, account_id, password.as_str())
        .await
        .expect("set refresh-rotation test password");

    let key_ring = test_key_ring();
    let enrollment = begin_totp_enrollment(
        &pool,
        Some(&key_ring),
        account_id,
        recent_reauthentication_time(),
        "Refresh rotation test factor",
        "refresh-rotation@example.test",
    )
    .await
    .expect("begin refresh-rotation TOTP enrollment");
    let secret = BASE32_NOPAD
        .decode(provisioning_secret(enrollment.otpauth_uri()).as_bytes())
        .expect("decode refresh-rotation TOTP secret");
    let code = current_totp_code(provisioning_secret(enrollment.otpauth_uri()));
    assert!(
        confirm_totp_enrollment(
            &pool,
            &key_ring,
            account_id,
            enrollment.credential_id,
            &code,
        )
        .await
        .expect("confirm refresh-rotation TOTP enrollment")
    );

    let original = create_session_with_totp(
        &pool,
        &key_ring,
        account_id,
        password.as_str(),
        enrollment.credential_id,
        &secret,
        Some("Refresh rotation test desktop"),
    )
    .await;

    // Inject a failure after the old token is marked used but before the new
    // token row can be inserted. The enclosing transaction must roll back both
    // the consumed marker and the access-token update.
    let suffix = Uuid::new_v4().simple().to_string();
    let function_name = format!("test_fail_refresh_insert_{suffix}");
    let trigger_name = format!("test_fail_refresh_receipt_{suffix}");
    sqlx::query(&format!(
        r#"CREATE FUNCTION {function_name}() RETURNS trigger LANGUAGE plpgsql AS $func$
           BEGIN
             IF NEW.session_id IN (
                 SELECT id FROM account_sessions WHERE account_id = '{account}'::UUID
             ) THEN
               RAISE EXCEPTION 'injected refresh-receipt insert failure';
             END IF;
             RETURN NEW;
           END;
           $func$"#,
        account = account_id,
    ))
    .execute(&pool)
    .await
    .expect("create scoped refresh receipt failure function");
    sqlx::query(&format!(
        "CREATE TRIGGER {trigger_name} BEFORE INSERT ON account_session_refresh_receipts FOR EACH ROW EXECUTE FUNCTION {function_name}()"
    ))
    .execute(&pool)
    .await
    .expect("create scoped refresh receipt failure trigger");

    let request_id = original.refresh_request_id;
    assert!(
        rotate_refresh_token_idempotent(
            &pool,
            &key_ring,
            original.refresh_token.as_str(),
            request_id,
        )
        .await
        .is_err(),
        "injected receipt failure must abort the complete refresh rotation"
    );
    let original_refresh_hash = Sha256::digest(original.refresh_token.as_bytes());
    let rollback_state = sqlx::query(
        "SELECT used_at IS NULL AS token_unused, replaced_by_hash IS NULL AS no_replacement \
         FROM account_session_refresh_tokens WHERE token_hash = $1",
    )
    .bind(&original_refresh_hash[..])
    .fetch_one(&pool)
    .await
    .expect("read refresh token after rolled-back rotation");
    assert!(
        rollback_state
            .try_get::<bool, _>("token_unused")
            .expect("unused marker")
    );
    assert!(
        rollback_state
            .try_get::<bool, _>("no_replacement")
            .expect("replacement marker")
    );
    let receipt_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM account_session_refresh_receipts WHERE refresh_token_hash = $1",
    )
    .bind(&original_refresh_hash[..])
    .fetch_one(&pool)
    .await
    .expect("read receipt count after rolled-back rotation");
    assert_eq!(
        receipt_count, 0,
        "a rolled-back rotation cannot leave a receipt"
    );
    assert!(
        authenticate_access_token(&pool, original.access_token.as_str())
            .await
            .expect("authenticate original access token after rollback")
            .is_some(),
        "a failed rotation must not invalidate the original access token"
    );

    sqlx::query(&format!(
        "DROP TRIGGER {trigger_name} ON account_session_refresh_receipts"
    ))
    .execute(&pool)
    .await
    .expect("drop scoped refresh failure trigger");
    sqlx::query(&format!("DROP FUNCTION {function_name}()"))
        .execute(&pool)
        .await
        .expect("drop scoped refresh failure function");

    let rotated = rotate_refresh_token_idempotent(
        &pool,
        &key_ring,
        original.refresh_token.as_str(),
        request_id,
    )
    .await
    .expect("rotate refresh token after removing injected failure");
    let retry = rotate_refresh_token_idempotent(
        &pool,
        &key_ring,
        original.refresh_token.as_str(),
        request_id,
    )
    .await
    .expect("retry retrieves the receipt created by the successful rotation");
    assert_eq!(rotated.access_token.as_str(), retry.access_token.as_str());
    assert_eq!(rotated.refresh_token.as_str(), retry.refresh_token.as_str());
    assert_eq!(rotated.refresh_request_id, retry.refresh_request_id);
    assert_eq!(rotated.session_id, original.session_id);
    assert!(
        authenticate_access_token(&pool, original.access_token.as_str())
            .await
            .expect("check replaced access token")
            .is_none(),
        "successful rotation must invalidate the previous access token"
    );
    assert!(
        authenticate_access_token(&pool, rotated.access_token.as_str())
            .await
            .expect("check replacement access token")
            .is_some()
    );
    let audit_suffix = Uuid::new_v4().simple().to_string();
    let audit_function = format!("test_fail_refresh_reuse_audit_{audit_suffix}");
    let audit_trigger = format!("test_fail_refresh_reuse_audit_{audit_suffix}");
    sqlx::query(&format!(
        r#"CREATE FUNCTION {audit_function}() RETURNS trigger LANGUAGE plpgsql AS $func$
           BEGIN
             IF NEW.account_id = '{account}'::UUID
                AND NEW.event_type = 'session.refresh_reuse_detected' THEN
               RAISE EXCEPTION 'injected refresh-reuse audit failure';
             END IF;
             RETURN NEW;
           END;
           $func$"#,
        account = account_id,
    ))
    .execute(&pool)
    .await
    .expect("create scoped refresh-reuse audit failure function");
    sqlx::query(&format!(
        "CREATE TRIGGER {audit_trigger} BEFORE INSERT ON account_session_security_events FOR EACH ROW EXECUTE FUNCTION {audit_function}()"
    ))
    .execute(&pool)
    .await
    .expect("create scoped refresh-reuse audit failure trigger");

    assert!(matches!(
        rotate_refresh_token_idempotent(
            &pool,
            &key_ring,
            original.refresh_token.as_str(),
            Uuid::new_v4(),
        )
        .await,
        Err(SessionError::RefreshTokenReuseDetected)
    ));

    sqlx::query(&format!(
        "DROP TRIGGER {audit_trigger} ON account_session_security_events"
    ))
    .execute(&pool)
    .await
    .expect("drop scoped refresh-reuse audit failure trigger");
    sqlx::query(&format!("DROP FUNCTION {audit_function}()"))
        .execute(&pool)
        .await
        .expect("drop scoped refresh-reuse audit failure function");
    let replay_audit_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM account_session_security_events \
         WHERE session_id = $1 AND event_type = 'session.refresh_reuse_detected'",
    )
    .bind(rotated.session_id)
    .fetch_one(&pool)
    .await
    .expect("read refresh-reuse audit count");
    assert_eq!(
        replay_audit_count, 0,
        "the injected audit failure must not undo session revocation"
    );
    assert!(
        authenticate_access_token(&pool, rotated.access_token.as_str())
            .await
            .expect("check access token after refresh-token replay")
            .is_none(),
        "replaying a consumed refresh token must revoke the whole session"
    );

    // Two clients racing with the same refresh token but different request IDs
    // must not receive two valid successor sessions. The row lock serializes
    // them: one rotates, then the other detects replay and revokes the session.
    let concurrent = create_session_with_totp(
        &pool,
        &key_ring,
        account_id,
        password.as_str(),
        enrollment.credential_id,
        &secret,
        Some("Concurrent refresh test desktop"),
    )
    .await;
    let first_request_id = concurrent.refresh_request_id;
    let second_request_id = Uuid::new_v4();
    let (first, second) = tokio::join!(
        rotate_refresh_token_idempotent(
            &pool,
            &key_ring,
            concurrent.refresh_token.as_str(),
            first_request_id,
        ),
        rotate_refresh_token_idempotent(
            &pool,
            &key_ring,
            concurrent.refresh_token.as_str(),
            second_request_id,
        ),
    );
    let first_reused = matches!(&first, Err(SessionError::RefreshTokenReuseDetected));
    let second_reused = matches!(&second, Err(SessionError::RefreshTokenReuseDetected));
    assert_ne!(
        first.is_ok(),
        second.is_ok(),
        "exactly one concurrent rotation succeeds"
    );
    assert_ne!(
        first_reused, second_reused,
        "the losing request detects token reuse"
    );
    let concurrent_access_token = first
        .ok()
        .or_else(|| second.ok())
        .expect("one concurrent request returned the rotated session")
        .access_token;
    assert!(
        authenticate_access_token(&pool, concurrent_access_token.as_str())
            .await
            .expect("check concurrent session after replay detection")
            .is_none(),
        "the losing concurrent replay must revoke the winning session"
    );

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("delete refresh-rotation test account");
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn idempotent_refresh_retry_returns_the_same_encrypted_rotation_receipt() {
    let pool = test_pool().await;
    let account_id = create_active_account(&pool).await;
    let password = test_password();
    set_initial_password(&pool, account_id, password.as_str())
        .await
        .expect("set idempotent-refresh test password");

    let key_ring = test_key_ring();
    let enrollment = begin_totp_enrollment(
        &pool,
        Some(&key_ring),
        account_id,
        recent_reauthentication_time(),
        "Idempotent refresh test factor",
        "idempotent-refresh@example.test",
    )
    .await
    .expect("begin idempotent-refresh TOTP enrollment");
    let secret = BASE32_NOPAD
        .decode(provisioning_secret(enrollment.otpauth_uri()).as_bytes())
        .expect("decode idempotent-refresh TOTP secret");
    let code = current_totp_code(provisioning_secret(enrollment.otpauth_uri()));
    assert!(
        confirm_totp_enrollment(
            &pool,
            &key_ring,
            account_id,
            enrollment.credential_id,
            &code,
        )
        .await
        .expect("confirm idempotent-refresh TOTP enrollment")
    );

    let original = create_session_with_totp(
        &pool,
        &key_ring,
        account_id,
        password.as_str(),
        enrollment.credential_id,
        &secret,
        Some("Idempotent refresh desktop"),
    )
    .await;
    let request_id = original.refresh_request_id;

    // Two copies of the same in-flight HTTP request must receive the exact same
    // successor credentials, not trigger the theft/replay revocation path.
    let (first, retry) = tokio::join!(
        rotate_refresh_token_idempotent(
            &pool,
            &key_ring,
            original.refresh_token.as_str(),
            request_id,
        ),
        rotate_refresh_token_idempotent(
            &pool,
            &key_ring,
            original.refresh_token.as_str(),
            request_id,
        ),
    );
    let first = first.expect("first idempotent rotation succeeds");
    let retry = retry.expect("concurrent retry retrieves the committed receipt");
    assert_eq!(first.session_id, retry.session_id);
    assert_eq!(first.access_token.as_str(), retry.access_token.as_str());
    assert_eq!(first.refresh_token.as_str(), retry.refresh_token.as_str());
    assert_eq!(first.refresh_request_id, retry.refresh_request_id);
    assert_ne!(first.refresh_request_id, request_id);
    assert_eq!(first.access_expires_at_unix, retry.access_expires_at_unix);
    assert!(
        authenticate_access_token(&pool, first.access_token.as_str())
            .await
            .expect("authenticate idempotently rotated access token")
            .is_some(),
        "same-ID retries must not revoke the resulting session"
    );

    // Simulate multiple rotations while the OS vault still contains the first
    // token/request-ID pair. Each encrypted receipt must carry the next ID so
    // startup restoration can walk the entire chain without guessing.
    let second = rotate_refresh_token_idempotent(
        &pool,
        &key_ring,
        first.refresh_token.as_str(),
        first.refresh_request_id,
    )
    .await
    .expect("rotate the successor refresh token");
    assert_ne!(second.refresh_request_id, first.refresh_request_id);
    let recovered_first = rotate_refresh_token_idempotent(
        &pool,
        &key_ring,
        original.refresh_token.as_str(),
        request_id,
    )
    .await
    .expect("recover the first rotation from the stale vault pair");
    assert_eq!(
        recovered_first.refresh_token.as_str(),
        first.refresh_token.as_str()
    );
    assert_eq!(recovered_first.refresh_request_id, first.refresh_request_id);
    let recovered_second = rotate_refresh_token_idempotent(
        &pool,
        &key_ring,
        recovered_first.refresh_token.as_str(),
        recovered_first.refresh_request_id,
    )
    .await
    .expect("recover the second rotation using its receipt-provided ID");
    assert_eq!(
        recovered_second.access_token.as_str(),
        second.access_token.as_str()
    );
    assert_eq!(
        recovered_second.refresh_token.as_str(),
        second.refresh_token.as_str()
    );
    assert_eq!(
        recovered_second.refresh_request_id,
        second.refresh_request_id
    );

    let original_hash = Sha256::digest(original.refresh_token.as_bytes());
    let ciphertext = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT ciphertext FROM account_session_refresh_receipts WHERE refresh_token_hash = $1",
    )
    .bind(&original_hash[..])
    .fetch_one(&pool)
    .await
    .expect("read encrypted refresh receipt");
    assert!(
        !ciphertext
            .windows(first.access_token.len())
            .any(|window| window == first.access_token.as_bytes()),
        "plaintext access token must never be stored in the receipt table"
    );
    assert!(
        !ciphertext
            .windows(first.refresh_token.len())
            .any(|window| window == first.refresh_token.as_bytes()),
        "plaintext refresh token must never be stored in the receipt table"
    );

    assert!(matches!(
        rotate_refresh_token_idempotent(
            &pool,
            &key_ring,
            original.refresh_token.as_str(),
            Uuid::new_v4(),
        )
        .await,
        Err(SessionError::RefreshTokenReuseDetected)
    ));
    assert!(
        authenticate_access_token(&pool, second.access_token.as_str())
            .await
            .expect("check access token after different-ID replay")
            .is_none(),
        "a different request ID must still revoke the session"
    );

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("delete idempotent-refresh test account");
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn expired_refresh_receipt_cannot_recover_a_rotated_session() {
    let pool = test_pool().await;
    let account_id = create_active_account(&pool).await;
    let password = test_password();
    set_initial_password(&pool, account_id, password.as_str())
        .await
        .expect("set expired-receipt test password");

    let key_ring = test_key_ring();
    let enrollment = begin_totp_enrollment(
        &pool,
        Some(&key_ring),
        account_id,
        recent_reauthentication_time(),
        "Expired receipt test factor",
        "expired-receipt@example.test",
    )
    .await
    .expect("begin expired-receipt TOTP enrollment");
    let secret = BASE32_NOPAD
        .decode(provisioning_secret(enrollment.otpauth_uri()).as_bytes())
        .expect("decode expired-receipt TOTP secret");
    let code = current_totp_code(provisioning_secret(enrollment.otpauth_uri()));
    assert!(
        confirm_totp_enrollment(
            &pool,
            &key_ring,
            account_id,
            enrollment.credential_id,
            &code,
        )
        .await
        .expect("confirm expired-receipt TOTP enrollment")
    );

    let original = create_session_with_totp(
        &pool,
        &key_ring,
        account_id,
        password.as_str(),
        enrollment.credential_id,
        &secret,
        Some("Expired receipt test desktop"),
    )
    .await;
    let request_id = original.refresh_request_id;
    let rotated = rotate_refresh_token_idempotent(
        &pool,
        &key_ring,
        original.refresh_token.as_str(),
        request_id,
    )
    .await
    .expect("rotate refresh token before receipt expiry");

    let original_hash = Sha256::digest(original.refresh_token.as_bytes());
    let expired = sqlx::query(
        "UPDATE account_session_refresh_receipts SET created_at = NOW() - INTERVAL '2 days', expires_at = NOW() - INTERVAL '1 second' \
         WHERE refresh_token_hash = $1 AND request_id = $2",
    )
    .bind(&original_hash[..])
    .bind(request_id)
    .execute(&pool)
    .await
    .expect("expire the original refresh receipt");
    assert_eq!(expired.rows_affected(), 1);

    assert!(matches!(
        rotate_refresh_token_idempotent(
            &pool,
            &key_ring,
            original.refresh_token.as_str(),
            request_id,
        )
        .await,
        Err(SessionError::RefreshTokenReuseDetected)
    ));
    assert!(
        authenticate_access_token(&pool, rotated.access_token.as_str())
            .await
            .expect("check access token after expired receipt replay")
            .is_none(),
        "an expired receipt must not recover credentials and must revoke the session"
    );

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("delete expired-receipt test account");
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn password_reset_is_one_time_and_replaces_the_password_atomically() {
    let pool = test_pool().await;
    let account_id = create_active_account(&pool).await;
    let email = format!("{account_id}@example.test");
    sqlx::query("UPDATE accounts SET email_verified_at = NOW() WHERE id = $1")
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("mark reset fixture email as verified");

    let old_password = test_password();
    let new_password = test_password();
    set_initial_password(&pool, account_id, old_password.as_str())
        .await
        .expect("set original password");

    let key_ring = test_key_ring();
    let enrollment = begin_totp_enrollment(
        &pool,
        Some(&key_ring),
        account_id,
        recent_reauthentication_time(),
        "Password reset fixture factor",
        &email,
    )
    .await
    .expect("begin password-reset fixture TOTP enrollment");
    let secret = BASE32_NOPAD
        .decode(provisioning_secret(enrollment.otpauth_uri()).as_bytes())
        .expect("decode password-reset fixture TOTP secret");
    let code = current_totp_code(provisioning_secret(enrollment.otpauth_uri()));
    assert!(
        confirm_totp_enrollment(
            &pool,
            &key_ring,
            account_id,
            enrollment.credential_id,
            &code,
        )
        .await
        .expect("confirm password-reset fixture TOTP enrollment")
    );
    let session = create_session_with_totp(
        &pool,
        &key_ring,
        account_id,
        old_password.as_str(),
        enrollment.credential_id,
        &secret,
        Some("Password reset fixture desktop"),
    )
    .await;

    assert!(
        request_password_reset(&pool, "unknown-address@example.test")
            .await
            .expect("request reset for unknown address")
            .is_none(),
        "unknown addresses must not receive reset proofs"
    );

    let first_proof = request_password_reset(&pool, &email)
        .await
        .expect("request first password reset")
        .expect("verified active account receives reset proof");
    let expired_proof = request_password_reset(&pool, &email)
        .await
        .expect("rotate password reset proof")
        .expect("second request issues a replacement proof");
    assert!(
        !reset_password(&pool, first_proof.token.as_str(), new_password.as_str())
            .await
            .expect("reject replaced reset proof"),
        "requesting a replacement must invalidate the previous proof"
    );
    // SHA-256 is appropriate here because the test proof is a 256-bit CSPRNG bearer token, not a password.
    let expired_proof_hash = Sha256::digest(expired_proof.token.as_bytes());
    sqlx::query(
        "UPDATE account_password_reset_tokens SET created_at = NOW() - INTERVAL '2 days', expires_at = NOW() - INTERVAL '1 second' \
         WHERE account_id = $1 AND token_hash = $2",
    )
    .bind(account_id)
    .bind(expired_proof_hash.as_slice())
    .execute(&pool)
    .await
    .expect("expire replacement reset proof");
    assert!(
        !reset_password(&pool, expired_proof.token.as_str(), new_password.as_str())
            .await
            .expect("reject expired reset proof"),
        "expired proofs must not change credentials"
    );

    let proof = request_password_reset(&pool, &email)
        .await
        .expect("request final password reset")
        .expect("verified active account receives reset proof");
    assert!(proof.token.starts_with("am_pw_"));
    assert!(matches!(
        reset_password(&pool, proof.token.as_str(), old_password.as_str()).await,
        Err(amethys_account_server::auth::password_reset::PasswordResetError::PasswordReuse)
    ));
    // SHA-256 is appropriate here because the test proof is a 256-bit CSPRNG bearer token, not a password.
    let proof_hash = Sha256::digest(proof.token.as_bytes());
    let stored_hash = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT token_hash FROM account_password_reset_tokens WHERE account_id = $1 AND token_hash = $2",
    )
    .bind(account_id)
    .bind(proof_hash.as_slice())
    .fetch_one(&pool)
    .await
    .expect("read stored password-reset digest");
    assert_eq!(stored_hash.len(), 32);
    assert_ne!(
        stored_hash.as_slice(),
        proof.token.as_bytes(),
        "the reset bearer token must never be persisted in plaintext"
    );

    assert!(
        reset_password(&pool, proof.token.as_str(), new_password.as_str())
            .await
            .expect("consume password reset proof"),
        "valid reset proof must replace the password"
    );
    assert!(
        !reset_password(&pool, proof.token.as_str(), &test_password())
            .await
            .expect("reject consumed reset proof"),
        "a reset proof must be one-time"
    );
    assert!(
        verify_login_password(&pool, &email, old_password.as_str())
            .await
            .expect("verify old password")
            .is_none(),
        "the previous password must no longer authenticate"
    );
    assert!(
        verify_login_password(&pool, &email, new_password.as_str())
            .await
            .expect("verify replacement password")
            .is_some(),
        "the replacement password must authenticate"
    );

    assert!(
        authenticate_access_token(&pool, session.access_token.as_str())
            .await
            .expect("check pre-reset session")
            .is_none(),
        "password reset must revoke every previously active session"
    );

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("delete password-reset test account");
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn expired_enrollment_cannot_be_confirmed() {
    let pool = test_pool().await;
    let account_id = create_active_account(&pool).await;
    let key_ring = test_key_ring();
    let enrollment = begin_totp_enrollment(
        &pool,
        Some(&key_ring),
        account_id,
        recent_reauthentication_time(),
        "Expired test factor",
        "expired@example.test",
    )
    .await
    .expect("begin TOTP enrollment");

    sqlx::query(
        "UPDATE mfa_credentials SET enrollment_expires_at = NOW() - INTERVAL '1 second' \
         WHERE id = $1",
    )
    .bind(enrollment.credential_id)
    .execute(&pool)
    .await
    .expect("expire test enrollment");

    let code = current_totp_code(provisioning_secret(enrollment.otpauth_uri()));
    let confirmed = confirm_totp_enrollment(
        &pool,
        &key_ring,
        account_id,
        enrollment.credential_id,
        &code,
    )
    .await
    .expect("expired confirmation returns a safe rejection");
    assert!(!confirmed);

    let renewed = begin_totp_enrollment(
        &pool,
        Some(&key_ring),
        account_id,
        recent_reauthentication_time(),
        "Renewed test factor",
        "renewed@example.test",
    )
    .await
    .expect("a new enrollment removes expired pending factors");
    let expired_factor_count =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM mfa_credentials WHERE id = $1")
            .bind(enrollment.credential_id)
            .fetch_one(&pool)
            .await
            .expect("count expired enrollment");
    assert_eq!(expired_factor_count, 0);
    assert!(renewed.expires_at_unix > recent_reauthentication_time());

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("delete test account");
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn password_credentials_are_hashed_verified_and_changed_with_session_revocation() {
    let pool = test_pool().await;
    let account_id = create_active_account(&pool).await;
    let email = format!("{account_id}@example.test");
    let original_password = test_password();
    let replacement_password = test_password();

    set_initial_password(&pool, account_id, original_password.as_str())
        .await
        .expect("set initial password");
    assert!(matches!(
        set_initial_password(&pool, account_id, original_password.as_str()).await,
        Err(PasswordError::CredentialAlreadyExists)
    ));

    let stored_hash = sqlx::query_scalar::<_, String>(
        "SELECT password_hash FROM password_credentials WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("read stored password hash");
    assert!(stored_hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    assert!(!stored_hash.contains(original_password.as_str()));

    assert!(
        verify_login_password(&pool, &email, original_password.as_str())
            .await
            .expect("verify correct password")
            .is_some()
    );
    assert!(
        verify_login_password(&pool, &email, &test_password())
            .await
            .expect("verify incorrect password")
            .is_none()
    );
    assert!(
        verify_login_password(&pool, "missing@example.test", original_password.as_str())
            .await
            .expect("verify missing account")
            .is_none()
    );

    let key_ring = test_key_ring();
    let enrollment = begin_totp_enrollment(
        &pool,
        Some(&key_ring),
        account_id,
        recent_reauthentication_time(),
        "Password test authenticator",
        &email,
    )
    .await
    .expect("begin password-test TOTP enrollment");
    let secret_base32 = provisioning_secret(enrollment.otpauth_uri());
    let secret = BASE32_NOPAD
        .decode(secret_base32.as_bytes())
        .expect("decode password-test TOTP secret");
    let initial_code = current_totp_code(secret_base32);
    assert!(
        confirm_totp_enrollment(
            &pool,
            &key_ring,
            account_id,
            enrollment.credential_id,
            &initial_code,
        )
        .await
        .expect("activate password-test TOTP factor")
    );
    let factor_id = enrollment.credential_id;

    let current_session = create_session_with_totp(
        &pool,
        &key_ring,
        account_id,
        original_password.as_str(),
        factor_id,
        &secret,
        Some("Current desktop"),
    )
    .await;
    sqlx::query(
        "UPDATE account_sessions SET mfa_authenticated_at = NOW() - INTERVAL '6 minutes' WHERE id = $1",
    )
    .bind(current_session.session_id)
    .execute(&pool)
    .await
    .expect("age the session MFA timestamp for the stale-reauth test");
    assert!(matches!(
        change_password(
            &pool,
            account_id,
            original_password.as_str(),
            replacement_password.as_str(),
            current_session.session_id,
        )
        .await,
        Err(PasswordError::RecentMfaAuthenticationRequired)
    ));

    let before_reauthentication =
        authenticate_access_token(&pool, current_session.access_token.as_str())
            .await
            .expect("authenticate before step-up")
            .expect("current session is active");
    assert!(
        reauthenticate_session_with_totp(
            &pool,
            &key_ring,
            account_id,
            current_session.session_id,
            factor_id,
            "not-a-code",
        )
        .await
        .expect("reject invalid step-up code")
        .is_none()
    );
    let step_up_code = next_unused_totp_code(&pool, factor_id, &secret).await;
    let step_up_time = reauthenticate_session_with_totp(
        &pool,
        &key_ring,
        account_id,
        current_session.session_id,
        factor_id,
        &step_up_code,
    )
    .await
    .expect("perform TOTP step-up")
    .expect("valid TOTP updates the session MFA timestamp");
    let after_reauthentication =
        authenticate_access_token(&pool, current_session.access_token.as_str())
            .await
            .expect("authenticate after step-up")
            .expect("current session remains active");
    assert_eq!(
        after_reauthentication.mfa_authenticated_at_unix,
        step_up_time
    );
    assert!(
        after_reauthentication.mfa_authenticated_at_unix
            >= before_reauthentication.mfa_authenticated_at_unix
    );
    let other_session = create_session_with_totp(
        &pool,
        &key_ring,
        account_id,
        original_password.as_str(),
        factor_id,
        &secret,
        Some("Other desktop"),
    )
    .await;

    assert!(matches!(
        change_password(
            &pool,
            account_id,
            &test_password(),
            replacement_password.as_str(),
            current_session.session_id,
        )
        .await,
        Err(PasswordError::CurrentPasswordInvalid)
    ));
    assert!(matches!(
        change_password(
            &pool,
            account_id,
            original_password.as_str(),
            original_password.as_str(),
            current_session.session_id,
        )
        .await,
        Err(PasswordError::PasswordReuse)
    ));
    change_password(
        &pool,
        account_id,
        original_password.as_str(),
        replacement_password.as_str(),
        current_session.session_id,
    )
    .await
    .expect("change password after MFA reauthentication");

    assert!(
        verify_login_password(&pool, &email, original_password.as_str())
            .await
            .expect("verify old password after change")
            .is_none()
    );
    assert!(
        verify_login_password(&pool, &email, replacement_password.as_str())
            .await
            .expect("verify replacement password")
            .is_some()
    );
    assert!(
        authenticate_access_token(&pool, current_session.access_token.as_str())
            .await
            .expect("current session remains valid")
            .is_some()
    );
    assert!(
        authenticate_access_token(&pool, other_session.access_token.as_str())
            .await
            .expect("other session was revoked after password change")
            .is_none()
    );

    sqlx::query(
        "UPDATE account_sessions SET mfa_authenticated_at = NOW() - INTERVAL '6 minutes' WHERE id = $1",
    )
    .bind(current_session.session_id)
    .execute(&pool)
    .await
    .expect("age MFA timestamp before logout");
    assert!(
        revoke_current_session(&pool, account_id, current_session.session_id)
            .await
            .expect("logout current session")
    );
    assert!(
        authenticate_access_token(&pool, current_session.access_token.as_str())
            .await
            .expect("check logged-out session")
            .is_none()
    );
    assert!(
        !revoke_current_session(&pool, account_id, current_session.session_id)
            .await
            .expect("repeated logout is idempotent")
    );

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("delete test account");
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn login_challenges_are_rate_limited_per_account_across_server_instances() {
    // Separate pools model independent server instances sharing one PostgreSQL database.
    let pool_a = test_pool().await;
    let pool_b = test_pool().await;
    let account_id = create_active_account(&pool_a).await;
    let password = test_password();
    set_initial_password(&pool_a, account_id, password.as_str())
        .await
        .expect("set rate-limit test password");

    let factor_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO mfa_credentials
           (id, account_id, kind, display_name, status, verified_at)
           VALUES ($1, $2, 'totp', 'Rate-limit test factor', 'active', NOW())"#,
    )
    .bind(factor_id)
    .bind(account_id)
    .execute(&pool_a)
    .await
    .expect("create active TOTP factor");

    // Fill all but one slot. The final two requests will race from independent pools.
    for _ in 0..7 {
        begin_password_login_challenge(&pool_a, account_id, password.as_str()).await;
    }

    let email = format!("{account_id}@example.test");
    let proof_a = verify_login_password(&pool_a, &email, password.as_str())
        .await
        .expect("verify password for first server instance")
        .expect("valid password yields first login proof");
    let proof_b = verify_login_password(&pool_b, &email, password.as_str())
        .await
        .expect("verify password for second server instance")
        .expect("valid password yields second login proof");

    let (result_a, result_b) = tokio::join!(
        begin_totp_login_challenge(&pool_a, proof_a),
        begin_totp_login_challenge(&pool_b, proof_b),
    );
    let results = [result_a, result_b];
    assert_eq!(
        results.iter().filter(|result| result.is_ok()).count(),
        1,
        "exactly one concurrent request must consume the final account-wide slot"
    );
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(
                result,
                Err(
                    amethys_account_server::auth::login_challenge::LoginChallengeError::RateLimited
                )
            ))
            .count(),
        1,
        "the other server instance must observe the shared rate limit"
    );

    sqlx::query(
        r#"UPDATE mfa_challenges
           SET created_at = NOW() - INTERVAL '16 minutes'
           WHERE account_id = $1 AND purpose = 'login' AND method = 'totp'"#,
    )
    .bind(account_id)
    .execute(&pool_a)
    .await
    .expect("age previous login challenges");

    let renewed = begin_password_login_challenge(&pool_b, account_id, password.as_str()).await;
    assert!(renewed.expires_at_unix > recent_reauthentication_time());

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(account_id)
        .execute(&pool_a)
        .await
        .expect("delete test account");
}
