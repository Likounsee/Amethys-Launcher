use std::{
    net::SocketAddr,
    sync::{mpsc, Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use amethys_account_server::{
    auth::login_rate_limit::LoginRateLimitKeyRing,
    http::{router, AppState},
    mailer::{AccountMailDelivery, MailerError},
    mfa::{
        secret::{TotpKeyRing, TotpSecretKey},
        totp::{generate_code, TotpAlgorithm, TotpDigits},
    },
    profile_assets::ProfileAssetStore,
};
use amethys_desktop::account_client::{AccountClient, ProfileAssetKind, SocialProfileUpdate};
use axum::serve;
use data_encoding::{BASE32_NOPAD, BASE64};
use sqlx::{postgres::PgPoolOptions, PgPool};
use tokio::{net::TcpListener, runtime::Builder, sync::oneshot};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Default)]
struct CapturingMailer {
    messages: Mutex<Vec<(String, String)>>,
    notifications: Mutex<Vec<(String, String)>>,
}

impl CapturingMailer {
    fn take_verification_token(&self, expected_recipient: &str) -> String {
        for _ in 0..200 {
            if let Some((recipient, token)) =
                self.messages.lock().expect("lock captured mail").pop()
            {
                assert_eq!(recipient, expected_recipient);
                return token;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("registration did not deliver a verification email");
    }

    fn take_email_change_token(&self, expected_recipient: &str) -> String {
        for _ in 0..200 {
            if let Some((recipient, token)) =
                self.messages.lock().expect("lock captured mail").pop()
            {
                assert_eq!(recipient, expected_recipient);
                return token;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("email change did not deliver a verification code");
    }

    fn take_password_reset_token(&self, expected_recipient: &str) -> String {
        for _ in 0..200 {
            if let Some((recipient, token)) =
                self.messages.lock().expect("lock captured mail").pop()
            {
                assert_eq!(recipient, expected_recipient);
                return token;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("password reset did not deliver an email");
    }
}

#[async_trait::async_trait]
impl AccountMailDelivery for CapturingMailer {
    async fn send_verification(
        &self,
        recipient: &str,
        _locale: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        self.messages
            .lock()
            .expect("lock captured mail")
            .push((recipient.to_owned(), token.as_str().to_owned()));
        Ok(())
    }

    async fn send_password_reset(
        &self,
        recipient: &str,
        _locale: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        self.messages
            .lock()
            .expect("lock captured mail")
            .push((recipient.to_owned(), token.as_str().to_owned()));
        Ok(())
    }

    async fn send_email_change(
        &self,
        recipient: &str,
        _locale: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        self.messages
            .lock()
            .expect("lock captured mail")
            .push((recipient.to_owned(), token.as_str().to_owned()));
        Ok(())
    }

    async fn send_notification(
        &self,
        recipient: &str,
        _locale: &str,
        kind: &str,
    ) -> Result<(), MailerError> {
        self.notifications
            .lock()
            .expect("lock captured notifications")
            .push((recipient.to_owned(), kind.to_owned()));
        Ok(())
    }
}

struct TestServer {
    address: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl TestServer {
    fn start(app: axum::Router) -> Self {
        let (ready_tx, ready_rx) = mpsc::channel();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let thread = thread::spawn(move || {
            let runtime = Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build HTTP test runtime");
            runtime.block_on(async move {
                let listener = TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("bind account HTTP test server");
                ready_tx
                    .send(listener.local_addr().expect("read test server address"))
                    .expect("publish test server address");
                serve(
                    listener,
                    app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .with_graceful_shutdown(async {
                    let _ = shutdown_rx.await;
                })
                .await
                .expect("serve account HTTP test routes");
            });
        });
        let address = ready_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("account HTTP test server starts");
        Self {
            address,
            shutdown: Some(shutdown_tx),
            thread: Some(thread),
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn test_pool(runtime: &tokio::runtime::Runtime) -> PgPool {
    let database_url = std::env::var("TEST_DATABASE_URL")
        .expect("TEST_DATABASE_URL must point to a migrated PostgreSQL test database");
    runtime.block_on(async {
        PgPoolOptions::new()
            .max_connections(8)
            .connect(&database_url)
            .await
            .expect("connect to PostgreSQL test database")
    })
}

fn wait_for_next_totp_step() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after Unix epoch")
        .as_secs();
    let seconds_until_next_step = 30 - (now % 30) + 1;
    std::thread::sleep(Duration::from_secs(seconds_until_next_step));
}

fn totp_code(uri: &str, step_offset: u64) -> String {
    let encoded_secret = uri
        .split_once("?secret=")
        .and_then(|(_, query)| query.split('&').next())
        .expect("otpauth URI contains a secret");
    let secret = BASE32_NOPAD
        .decode(encoded_secret.as_bytes())
        .expect("decode TOTP secret");
    let step = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after Unix epoch")
        .as_secs()
        / 30
        + step_offset;
    generate_code(&secret, step, TotpAlgorithm::Sha1, TotpDigits::Six)
        .expect("generate test TOTP code")
}

#[test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
fn desktop_client_completes_registration_totp_login_refresh_and_logout_over_http() {
    let runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("build database test runtime");
    let pool = test_pool(&runtime);
    let mut old_encryption_key = Zeroizing::new([0_u8; 32]);
    let mut active_encryption_key = Zeroizing::new([0_u8; 32]);
    getrandom::fill(&mut *old_encryption_key).expect("generate retiring test encryption key");
    getrandom::fill(&mut *active_encryption_key).expect("generate active test encryption key");
    let old_key_ring = Arc::new(
        TotpKeyRing::new(
            "e2e-v1",
            [TotpSecretKey::new("e2e-v1", *old_encryption_key)],
        )
        .expect("construct retiring TOTP key ring"),
    );
    let key_ring = Arc::new(
        TotpKeyRing::new(
            "e2e-v2",
            [
                TotpSecretKey::new("e2e-v1", *old_encryption_key),
                TotpSecretKey::new("e2e-v2", *active_encryption_key),
            ],
        )
        .expect("construct overlapping TOTP key ring"),
    );
    let mut old_mail_encryption_key = Zeroizing::new([0_u8; 32]);
    let mut active_mail_encryption_key = Zeroizing::new([0_u8; 32]);
    getrandom::fill(&mut *old_mail_encryption_key).expect("generate retiring mail outbox key");
    getrandom::fill(&mut *active_mail_encryption_key).expect("generate active mail outbox key");
    let old_mail_key_ring = Arc::new(
        TotpKeyRing::new(
            "mail-e2e-v1",
            [TotpSecretKey::new("mail-e2e-v1", *old_mail_encryption_key)],
        )
        .expect("construct retiring mail outbox key ring"),
    );
    let mail_key_ring = Arc::new(
        TotpKeyRing::new(
            "mail-e2e-v2",
            [
                TotpSecretKey::new("mail-e2e-v1", *old_mail_encryption_key),
                TotpSecretKey::new("mail-e2e-v2", *active_mail_encryption_key),
            ],
        )
        .expect("construct overlapping mail outbox key ring"),
    );
    let mailer = Arc::new(CapturingMailer::default());
    let mail_delivery: Arc<dyn AccountMailDelivery> = mailer.clone();
    let login_rate_limit_keyring = Arc::new(
        LoginRateLimitKeyRing::new("e2e-rate-v1", [("e2e-rate-v1".to_owned(), [0x73; 32])])
            .expect("construct test password-login HMAC key ring"),
    );
    let asset_root =
        std::env::temp_dir().join(format!("amethys-account-e2e-assets-{}", Uuid::new_v4()));
    let app = router(
        AppState::new(pool.clone(), Some(Arc::clone(&key_ring)))
            .with_profile_asset_store(ProfileAssetStore::new(asset_root.clone()))
            .with_password_login_limiter(login_rate_limit_keyring, 8, 60)
            .with_endpoint_rate_limit(32, Duration::from_secs(15 * 60))
            .with_mail_outbox_keyring(Some(Arc::clone(&mail_key_ring)))
            .with_account_mail_delivery(Some(mail_delivery)),
    );
    let server = TestServer::start(app);
    let client = AccountClient::new(&format!("http://{}", server.address))
        .expect("construct desktop account API client");

    let mut email = format!("desktop-e2e-{}@example.test", Uuid::new_v4());
    let password = format!("Amethys E2E test {}!", Uuid::new_v4());
    let replacement_password = format!("Amethys E2E replacement {}!", Uuid::new_v4());

    let accepted = client
        .register(&email, password.as_str())
        .expect("register account through desktop HTTP client");
    assert_eq!(accepted.status, "accepted");
    let verification_code = mailer.take_verification_token(&email);

    let onboarding = client
        .verify_email(&email, &verification_code)
        .expect("consume six-digit email verification code through HTTP");
    assert!(onboarding.onboarding_token.starts_with("am_on_"));

    let enrollment = client
        .begin_initial_totp(
            &onboarding.onboarding_token,
            "Desktop authenticator",
            &email,
        )
        .expect("begin first TOTP enrollment through HTTP");
    assert!(enrollment
        .otpauth_uri
        .starts_with("otpauth://totp/Amethys:"));
    client
        .confirm_initial_totp(
            &onboarding.onboarding_token,
            &enrollment.credential_id,
            &totp_code(&enrollment.otpauth_uri, 0),
        )
        .expect("activate account with first TOTP code over HTTP");

    // Simulate a deployment that has switched the active key while retaining
    // the retiring version, then prove the online worker migrates live factors.
    let credential_id =
        Uuid::parse_str(&enrollment.credential_id).expect("parse TOTP credential ID");
    let (stored_version, stored_ciphertext): (String, Vec<u8>) = runtime
        .block_on(
            sqlx::query_as(
                "SELECT encryption_key_version, encrypted_secret FROM totp_credentials \
             WHERE mfa_credential_id = $1",
            )
            .bind(credential_id)
            .fetch_one(&pool),
        )
        .expect("read active TOTP ciphertext");
    let secret = key_ring
        .decrypt(&stored_version, credential_id, &stored_ciphertext)
        .expect("decrypt TOTP with active key ring");
    let (retiring_version, retiring_ciphertext) = old_key_ring
        .encrypt(credential_id, secret.as_slice())
        .expect("encrypt TOTP with retiring key");
    runtime
        .block_on(
            sqlx::query(
                "UPDATE totp_credentials SET encryption_key_version = $2, encrypted_secret = $3 \
             WHERE mfa_credential_id = $1",
            )
            .bind(credential_id)
            .bind(retiring_version)
            .bind(retiring_ciphertext)
            .execute(&pool),
        )
        .expect("place TOTP ciphertext on retiring key");
    let rotated_totp = runtime
        .block_on(amethys_account_server::key_rotation::rotate_totp_batch(
            &pool, &key_ring,
        ))
        .expect("rotate TOTP ciphertext online");
    assert_eq!(rotated_totp.rotated, 1);
    assert_eq!(rotated_totp.failed, 0);
    let active_totp_version: String = runtime
        .block_on(
            sqlx::query_scalar(
                "SELECT encryption_key_version FROM totp_credentials WHERE mfa_credential_id = $1",
            )
            .bind(credential_id)
            .fetch_one(&pool),
        )
        .expect("read rotated TOTP key version");
    assert_eq!(active_totp_version, "e2e-v2");

    let challenge = client
        .login(&email, password.as_str(), Some("Amethys desktop E2E"))
        .expect("start password login over HTTP");
    assert_eq!(challenge.factors.len(), 1);
    assert!(!challenge.passkey_available);
    let factor_id = challenge.factors[0].id.clone();
    let session = client
        .verify_login_totp(
            &challenge,
            &factor_id,
            &totp_code(&enrollment.otpauth_uri, 1),
            Some("Amethys desktop E2E"),
        )
        .expect("complete TOTP login over HTTP");

    assert!(!session.refresh_request_id.is_nil());

    // Every verified account receives an Amethys-native social profile before
    // any external platform is linked.
    let initial_social_profile = client
        .social_profile(&session.access_token)
        .expect("new account has an Amethys social profile");
    assert!(initial_social_profile.handle.starts_with("player_"));
    let social_handle = format!("e2e_{}", &Uuid::new_v4().simple().to_string()[..12]);
    client
        .update_social_profile(
            &session.access_token,
            &SocialProfileUpdate {
                handle: &social_handle,
                bio: "Profil social Amethys de test.",
                profile_visibility: "public",
                activity_visibility: "friends",
                show_presence: true,
                show_game_activity: true,
                preferred_locale: Some("en-GB"),
            },
        )
        .expect("update the Amethys-native social profile");
    let social_profile = client
        .social_profile(&session.access_token)
        .expect("read the updated Amethys social profile");
    assert_eq!(social_profile.handle, social_handle);
    assert_eq!(social_profile.bio, "Profil social Amethys de test.");
    assert_eq!(social_profile.profile_visibility, "public");
    let public_profile = client
        .public_social_profile(&session.access_token, &social_handle)
        .expect("owner can read their public profile");
    assert_eq!(public_profile.handle, social_handle);
    let avatar_png = BASE64
        .decode(b"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==")
        .expect("decode one-pixel PNG fixture");
    let first_avatar_key = client
        .upload_profile_asset(
            &session.access_token,
            ProfileAssetKind::Avatar,
            "image/png",
            &avatar_png,
        )
        .expect("upload normalized profile avatar");
    assert!(first_avatar_key.starts_with("avatar/"));
    let profile_with_avatar = client
        .social_profile(&session.access_token)
        .expect("read profile with avatar");
    assert_eq!(
        profile_with_avatar.avatar_asset_key.as_deref(),
        Some(first_avatar_key.as_str())
    );
    let avatar_key = client
        .upload_profile_asset(
            &session.access_token,
            ProfileAssetKind::Avatar,
            "image/png",
            &avatar_png,
        )
        .expect("replace profile avatar");
    assert_ne!(first_avatar_key, avatar_key);
    assert!(!asset_root.join(&first_avatar_key).exists());

    let banner_key = client
        .upload_profile_asset(
            &session.access_token,
            ProfileAssetKind::Banner,
            "image/png",
            &avatar_png,
        )
        .expect("upload profile banner");
    assert!(banner_key.starts_with("banner/"));
    let profile_with_assets = client
        .social_profile(&session.access_token)
        .expect("read profile with avatar and banner");
    assert_eq!(
        profile_with_assets.avatar_asset_key.as_deref(),
        Some(avatar_key.as_str())
    );
    assert_eq!(
        profile_with_assets.banner_asset_key.as_deref(),
        Some(banner_key.as_str())
    );

    client
        .delete_profile_asset(&session.access_token, ProfileAssetKind::Avatar)
        .expect("delete profile avatar");
    client
        .delete_profile_asset(&session.access_token, ProfileAssetKind::Banner)
        .expect("delete profile banner");
    let profile_without_assets = client
        .social_profile(&session.access_token)
        .expect("read profile after asset deletion");
    assert!(profile_without_assets.avatar_asset_key.is_none());
    assert!(profile_without_assets.banner_asset_key.is_none());

    // Completed game sessions are idempotent and aggregated per account/game.
    let game_session_id = Uuid::new_v4();
    let game_session_started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_secs() as i64
        - 600;
    let game_session_ended = game_session_started + 600;
    client
        .record_game_session(
            &session.access_token,
            game_session_id,
            "amethys-test-game-1",
            "Amethys E2E Game",
            game_session_started,
            game_session_ended,
        )
        .expect("record game session");
    client
        .record_game_session(
            &session.access_token,
            game_session_id,
            "amethys-test-game-1",
            "Amethys E2E Game",
            game_session_started,
            game_session_ended,
        )
        .expect("identical session retry is idempotent");
    let game_activity = client
        .game_activity(&session.access_token)
        .expect("read game activity");
    let tracked_game = game_activity
        .iter()
        .find(|entry| entry.external_game_id == "amethys-test-game-1")
        .expect("tracked game");
    assert_eq!(tracked_game.game_title, "Amethys E2E Game");
    assert_eq!(tracked_game.total_play_seconds, 600);

    let first_account_id: Uuid = runtime
        .block_on(
            sqlx::query_scalar("SELECT id FROM accounts WHERE email_normalized = $1")
                .bind(&email)
                .fetch_one(&pool),
        )
        .expect("resolve the first E2E account ID");
    let achievement_id = Uuid::new_v4();
    runtime
        .block_on(
            sqlx::query(
                "INSERT INTO account_game_achievements
         (id, account_id, source, external_game_id, external_achievement_id,
          title_snapshot, description_snapshot, progress_current, progress_target, unlocked_at)
         VALUES ($1, $2, 'amethys', 'amethys-test-game-1', 'first-win',
                 'Première victoire', 'Terminer une partie de test', 1, 1, NOW())",
            )
            .bind(achievement_id)
            .bind(first_account_id)
            .execute(&pool),
        )
        .expect("seed an unlocked test achievement");
    let own_gaming = client
        .public_profile_gaming(Some(&session.access_token), &social_handle)
        .expect("owner can read own activity and achievements");
    assert_eq!(own_gaming.game_activity.len(), 1);
    assert_eq!(own_gaming.achievements.len(), 1);
    assert_eq!(own_gaming.achievements[0].title, "Première victoire");
    assert!(
        client.public_profile_gaming(None, &social_handle).is_err(),
        "public profile must not expose friends-only gaming data"
    );
    let unauthenticated_activity = client
        .game_activity("invalid-session-token")
        .expect_err("game activity requires authentication");
    assert_eq!(unauthenticated_activity.status, Some(401));
    let conflicting_retry = client
        .record_game_session(
            &session.access_token,
            game_session_id,
            "amethys-test-game-1",
            "Different title",
            game_session_started,
            game_session_ended,
        )
        .expect_err("session UUID cannot be reused with different data");
    assert_eq!(conflicting_retry.status, Some(409));
    let second_game_session_id = Uuid::new_v4();
    client
        .record_game_session(
            &session.access_token,
            second_game_session_id,
            "amethys-test-game-1",
            "Amethys E2E Game",
            game_session_started - 900,
            game_session_started - 600,
        )
        .expect("record a second game session");
    let aggregated_activity = client
        .game_activity(&session.access_token)
        .expect("read aggregated game activity");
    let aggregated_game = aggregated_activity
        .iter()
        .find(|entry| entry.external_game_id == "amethys-test-game-1")
        .expect("aggregated game remains present");
    assert_eq!(aggregated_game.total_play_seconds, 900);

    assert_eq!(
        client
            .public_social_profile_anonymous(&social_handle)
            .expect("public profile is readable without a session")
            .handle,
        social_handle
    );
    assert!(client
        .friends(&session.access_token)
        .expect("list empty friend list")
        .is_empty());
    assert!(client
        .friend_requests(&session.access_token)
        .expect("list empty friend requests")
        .is_empty());
    let self_friend_request = client
        .request_friend(&session.access_token, &social_handle)
        .expect_err("an account cannot send a friend request to itself");
    assert_eq!(self_friend_request.status, Some(409));

    let handle_cooldown = client
        .update_social_profile(
            &session.access_token,
            &SocialProfileUpdate {
                handle: "another_e2e_handle",
                bio: "This handle change must be rejected during cooldown.",
                profile_visibility: "public",
                activity_visibility: "friends",
                show_presence: true,
                show_game_activity: true,
                preferred_locale: None,
            },
        )
        .expect_err("a second handle change inside 30 days must be rejected");
    assert_eq!(handle_cooldown.status, Some(409));

    client
        .update_social_profile(
            &session.access_token,
            &SocialProfileUpdate {
                handle: &social_handle,
                bio: "Profil privé.",
                profile_visibility: "private",
                activity_visibility: "private",
                show_presence: false,
                show_game_activity: false,
                preferred_locale: None,
            },
        )
        .expect("update privacy without changing the handle");
    let private_profile = client
        .social_profile(&session.access_token)
        .expect("owner can read a private profile");
    assert_eq!(private_profile.profile_visibility, "private");
    assert_eq!(private_profile.activity_visibility, "private");
    assert!(client
        .public_social_profile_anonymous(&social_handle)
        .is_err());
    assert!(!private_profile.show_presence);
    assert!(!private_profile.show_game_activity);

    // Create a second independent Amethys account to exercise real friendship
    // direction, acceptance, friends-only visibility and block ownership.
    let second_email = format!("desktop-e2e-friend-{}@example.test", Uuid::new_v4());
    client
        .register(&second_email, password.as_str())
        .expect("register second account");
    let second_verification = mailer.take_verification_token(&second_email);
    let second_onboarding = client
        .verify_email(&second_email, &second_verification)
        .expect("verify second account email");
    let second_enrollment = client
        .begin_initial_totp(
            &second_onboarding.onboarding_token,
            "Friend test authenticator",
            &second_email,
        )
        .expect("begin second account TOTP");
    client
        .confirm_initial_totp(
            &second_onboarding.onboarding_token,
            &second_enrollment.credential_id,
            &totp_code(&second_enrollment.otpauth_uri, 0),
        )
        .expect("activate second account");
    let second_challenge = client
        .login(&second_email, password.as_str(), Some("Amethys friend E2E"))
        .expect("start second account login");
    let second_session = client
        .verify_login_totp(
            &second_challenge,
            &second_challenge.factors[0].id,
            &totp_code(&second_enrollment.otpauth_uri, 1),
            Some("Amethys friend E2E"),
        )
        .expect("authenticate second account");
    let second_activity = client
        .game_activity(&second_session.access_token)
        .expect("read second account's own game activity");
    assert!(
        !second_activity
            .iter()
            .any(|entry| entry.external_game_id == "amethys-test-game-1"),
        "game activity must never leak between accounts"
    );
    let second_handle = client
        .social_profile(&second_session.access_token)
        .expect("read second account's native profile")
        .handle;

    client
        .update_social_profile(
            &session.access_token,
            &SocialProfileUpdate {
                handle: &social_handle,
                bio: "Visible uniquement par mes amis.",
                profile_visibility: "friends",
                activity_visibility: "friends",
                show_presence: true,
                show_game_activity: true,
                preferred_locale: None,
            },
        )
        .expect("set first profile visibility to friends");
    assert!(
        client
            .public_social_profile(&second_session.access_token, &social_handle)
            .is_err(),
        "friends-only profile must be hidden before friendship acceptance"
    );
    assert!(
        client
            .public_social_profile_anonymous(&social_handle)
            .is_err(),
        "friends-only profile must remain hidden from anonymous visitors"
    );

    client
        .request_friend(&session.access_token, &second_handle)
        .expect("send friend request from first account");
    let incoming = client
        .friend_requests(&second_session.access_token)
        .expect("list second account incoming request");
    assert!(incoming
        .iter()
        .any(|request| request.handle == social_handle && !request.requested_by_me));
    client
        .accept_friend(&second_session.access_token, &social_handle)
        .expect("accept incoming friend request");
    assert!(client
        .friends(&session.access_token)
        .expect("list accepted friends")
        .iter()
        .any(|friend| friend.handle == second_handle));
    assert_eq!(
        client
            .public_social_profile(&second_session.access_token, &social_handle)
            .expect("accepted friend can read friends-only profile")
            .handle,
        social_handle
    );
    let friend_gaming = client
        .public_profile_gaming(Some(&second_session.access_token), &social_handle)
        .expect("accepted friend can read friends-only gaming activity");
    assert_eq!(friend_gaming.achievements.len(), 1);

    client
        .block_friend(&session.access_token, &second_handle)
        .expect("block accepted friend");
    assert!(
        client
            .public_social_profile(&second_session.access_token, &social_handle)
            .is_err(),
        "blocking must immediately revoke friends-only visibility"
    );
    assert!(
        client
            .public_profile_gaming(Some(&second_session.access_token), &social_handle)
            .is_err(),
        "blocking must immediately revoke friends-only gaming visibility"
    );
    assert!(
        client
            .request_friend(&second_session.access_token, &social_handle)
            .is_err(),
        "a blocked account cannot send a new friend request"
    );
    client
        .unblock_friend(&session.access_token, &second_handle)
        .expect("unblock account using block owner");
    client
        .request_friend(&second_session.access_token, &social_handle)
        .expect("send a fresh request after unblock");
    let incoming_after_unblock = client
        .friend_requests(&session.access_token)
        .expect("read incoming request after unblock");
    assert!(incoming_after_unblock
        .iter()
        .any(|request| request.handle == second_handle && !request.requested_by_me));
    client
        .decline_friend_request(&session.access_token, &second_handle)
        .expect("decline incoming friend request");
    assert!(client
        .friend_requests(&second_session.access_token)
        .expect("read outgoing requests after decline")
        .is_empty());

    let disabled_passkey = client
        .begin_passkey_enrollment(&session.access_token, "E2E test passkey")
        .expect_err("passkey enrollment must fail closed without RP configuration");
    assert_eq!(disabled_passkey.status, Some(503));

    let factors = client
        .factors(&session.access_token)
        .expect("list authenticated TOTP factors");
    assert_eq!(factors.len(), 1);
    assert_eq!(factors[0].id, factor_id);

    let profile = client
        .account_profile(&session.access_token)
        .expect("read authenticated account profile");
    assert_eq!(profile.email, email);
    client
        .update_account_display_name(&session.access_token, "Desktop E2E Player")
        .expect("update account display name");
    let updated_profile = client
        .account_profile(&session.access_token)
        .expect("read updated account profile");
    assert_eq!(
        updated_profile.display_name.as_deref(),
        Some("Desktop E2E Player")
    );

    let old_email = email.clone();
    let new_email = format!("desktop-e2e-new-{}@example.test", Uuid::new_v4());
    let email_change = client
        .request_email_change(&session.access_token, &new_email)
        .expect("request email change after recent MFA");
    assert_eq!(email_change.status, "accepted");
    let email_change_token = mailer.take_email_change_token(&new_email);
    client
        .confirm_email_change(&session.access_token, &email_change_token)
        .expect("confirm one-time email change proof");
    assert!(
        client
            .confirm_email_change(&session.access_token, &email_change_token)
            .is_err(),
        "a consumed email-change proof must not be reusable"
    );
    email = new_email;
    assert!(
        client
            .login(&old_email, password.as_str(), Some("Old email must fail"))
            .is_err(),
        "the old email address must no longer authenticate"
    );
    let changed_profile = client
        .account_profile(&session.access_token)
        .expect("read profile after email change");
    assert_eq!(changed_profile.email, email);
    assert_eq!(
        changed_profile.display_name.as_deref(),
        Some("Desktop E2E Player")
    );

    let sessions = client
        .sessions(&session.access_token)
        .expect("list authenticated sessions");
    assert_eq!(sessions.len(), 1);
    assert!(sessions[0].is_current);
    assert_eq!(sessions[0].session_id, session.session_id);

    runtime.block_on(async {
        sqlx::query(
            "UPDATE account_sessions SET mfa_authenticated_at = NOW() - INTERVAL '6 minutes' WHERE id = $1",
        )
        .bind(Uuid::parse_str(&session.session_id).expect("parse current session ID"))
        .execute(&pool)
        .await
        .expect("age the current session MFA timestamp");
    });
    let stale_recovery_rotation = match client.regenerate_recovery_codes(&session.access_token) {
        Err(error) => error,
        Ok(_) => panic!("recovery-code rotation must reject stale MFA"),
    };
    assert_eq!(stale_recovery_rotation.status, Some(403));
    let stale_password_change = client
        .change_password(
            &session.access_token,
            password.as_str(),
            &replacement_password,
        )
        .expect_err("password change must reject stale MFA");
    assert_eq!(stale_password_change.status, Some(403));

    wait_for_next_totp_step();
    let step_up_code = totp_code(&enrollment.otpauth_uri, 1);
    client
        .reauthenticate_totp(&session.access_token, &factor_id, &step_up_code)
        .expect("perform recent TOTP step-up over HTTP");
    let recovery_codes = client
        .regenerate_recovery_codes(&session.access_token)
        .expect("regenerate one-time recovery codes over HTTP");
    assert_eq!(recovery_codes.codes.len(), 10);
    assert!(recovery_codes.codes.iter().all(|code| code.len() == 26));

    let refresh_request_id = session.refresh_request_id;
    let rotated = client
        .refresh(&session.refresh_token, refresh_request_id)
        .expect("rotate refresh token over HTTP");
    let retried = client
        .refresh(&session.refresh_token, refresh_request_id)
        .expect("retry the committed refresh request with the same idempotency key");
    assert_eq!(rotated.access_token, retried.access_token);
    assert_eq!(rotated.refresh_token, retried.refresh_token);
    assert_eq!(rotated.refresh_request_id, retried.refresh_request_id);
    assert_ne!(rotated.refresh_token, session.refresh_token);
    assert!(
        client.sessions(&rotated.access_token).is_ok(),
        "the rotated access token remains authenticated"
    );

    let recovery_login_challenge = client
        .login(&email, password.as_str(), Some("Amethys recovery E2E"))
        .expect("start a second password login for recovery");
    let recovery_session = client
        .verify_login_recovery(
            &recovery_login_challenge,
            &recovery_codes.codes[0],
            Some("Amethys recovery E2E"),
        )
        .expect("complete password login with one-time recovery code");
    assert!(
        client.sessions(&recovery_session.access_token).is_ok(),
        "recovery login must issue a valid authenticated session"
    );
    let replayed_recovery = client.verify_login_recovery(
        &recovery_login_challenge,
        &recovery_codes.codes[0],
        Some("Amethys recovery replay"),
    );
    assert!(
        replayed_recovery.is_err(),
        "the consumed recovery challenge and code must not be replayable"
    );
    let invalid_new_password = client
        .change_password(&rotated.access_token, password.as_str(), "too short")
        .expect_err("password policy must be enforced over HTTP");
    assert_eq!(invalid_new_password.status, Some(400));

    let wrong_current_password = client
        .change_password(
            &rotated.access_token,
            &format!("Amethys incorrect current password {}", Uuid::new_v4()),
            &replacement_password,
        )
        .expect_err("current password must be verified");
    assert_eq!(wrong_current_password.status, Some(401));

    let reused_password = client
        .change_password(&rotated.access_token, password.as_str(), password.as_str())
        .expect_err("the current password cannot be reused");
    assert_eq!(reused_password.status, Some(409));

    client
        .change_password(
            &rotated.access_token,
            password.as_str(),
            replacement_password.as_str(),
        )
        .expect("change password after fresh TOTP reauthentication");

    assert!(
        client.sessions(&rotated.access_token).is_ok(),
        "the current session remains active after password change"
    );
    let revoked_recovery_session = client
        .sessions(&recovery_session.access_token)
        .expect_err("password change must revoke all other active sessions");
    assert_eq!(revoked_recovery_session.status, Some(401));
    let old_password_login =
        match client.login(&email, password.as_str(), Some("Old password must fail")) {
            Err(error) => error,
            Ok(_) => panic!("the old password must no longer authenticate"),
        };
    assert_eq!(old_password_login.status, Some(401));

    // The TOTP step used for password-change reauthentication cannot be replayed.
    wait_for_next_totp_step();
    let replacement_challenge = client
        .login(
            &email,
            replacement_password.as_str(),
            Some("Amethys password-change E2E"),
        )
        .expect("the replacement password must authenticate");
    let replacement_session = client
        .verify_login_totp(
            &replacement_challenge,
            &factor_id,
            &totp_code(&enrollment.otpauth_uri, 1),
            Some("Amethys password-change E2E"),
        )
        .expect("complete MFA login with the replacement password");
    client
        .logout(&replacement_session.access_token)
        .expect("logout replacement-password session");

    client
        .logout(&rotated.access_token)
        .expect("revoke current session over HTTP");
    let unauthorized = client
        .sessions(&rotated.access_token)
        .expect_err("logged-out access token must no longer work");
    assert_eq!(unauthorized.status, Some(401));
    let revoked_refresh = match client.refresh(&rotated.refresh_token, rotated.refresh_request_id) {
        Err(error) => error,
        Ok(_) => panic!("logout must revoke the current refresh token"),
    };
    assert_eq!(revoked_refresh.status, Some(401));

    let accepted = client
        .request_password_reset(&email)
        .expect("request email password recovery");
    assert_eq!(accepted.status, "accepted");
    let reset_token = mailer.take_password_reset_token(&email);
    client
        .confirm_password_reset(&reset_token, password.as_str())
        .expect("consume one-time password recovery proof");

    let previous_password = match client.login(
        &email,
        replacement_password.as_str(),
        Some("Previous password"),
    ) {
        Err(error) => error,
        Ok(_) => panic!("password recovery must invalidate the previous password"),
    };
    assert_eq!(previous_password.status, Some(401));

    wait_for_next_totp_step();
    let reset_challenge = client
        .login(&email, password.as_str(), Some("Password recovery E2E"))
        .expect("the recovered password must authenticate");
    let reset_session = client
        .verify_login_totp(
            &reset_challenge,
            &factor_id,
            &totp_code(&enrollment.otpauth_uri, 1),
            Some("Password recovery E2E"),
        )
        .expect("MFA remains required after password recovery");
    client
        .logout(&reset_session.access_token)
        .expect("logout after password recovery");

    // Reusing a rotated refresh token with a different request ID revokes the
    // session and must enqueue a security alert without exposing token material.
    wait_for_next_totp_step();
    let replay_challenge = client
        .login(
            &email,
            password.as_str(),
            Some("Amethys replay-detection E2E"),
        )
        .expect("start a session for refresh-reuse detection");
    let replay_session = client
        .verify_login_totp(
            &replay_challenge,
            &factor_id,
            &totp_code(&enrollment.otpauth_uri, 1),
            Some("Amethys replay-detection E2E"),
        )
        .expect("complete MFA for refresh-reuse detection");
    client
        .refresh(
            &replay_session.refresh_token,
            replay_session.refresh_request_id,
        )
        .expect("rotate the replay-detection refresh token");
    let replayed_refresh = client.refresh(&replay_session.refresh_token, Uuid::new_v4());
    let replayed_refresh = match replayed_refresh {
        Err(error) => error,
        Ok(_) => panic!("a different request ID must trigger refresh-token reuse detection"),
    };
    assert_eq!(replayed_refresh.status, Some(401));

    runtime.block_on(async {
        amethys_account_server::mail_outbox::deliver_notification_batch(&pool, mailer.as_ref())
            .await
            .expect("deliver queued account notifications through the durable outbox");

        let account_id =
            sqlx::query_scalar::<_, Uuid>("SELECT id FROM accounts WHERE email_normalized = $1")
                .bind(&email)
                .fetch_one(&pool)
                .await
                .expect("read E2E account ID");
        let (delivered, pending): (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*) FILTER (WHERE status = 'delivered' AND encrypted_token IS NULL), \
                    COUNT(*) FILTER (WHERE status IN ('pending', 'processing')) \
             FROM account_mail_outbox WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_one(&pool)
        .await
        .expect("inspect durable mail outbox lifecycle");
        assert!(
            delivered >= 3,
            "verification, email-change and reset mail must be acknowledged"
        );
        assert_eq!(pending, 0, "all test mail must leave the pending queue");

        let mut delivered_notifications = Vec::new();
        for _ in 0..100 {
            delivered_notifications = sqlx::query_scalar::<_, String>(
                "SELECT notification_kind FROM account_notification_outbox \
                 WHERE account_id = $1 AND status = 'delivered'",
            )
            .bind(account_id)
            .fetch_all(&pool)
            .await
            .expect("inspect delivered account notifications");
            if delivered_notifications.iter().any(|kind| kind == "device")
                && delivered_notifications.iter().any(|kind| kind == "security")
                && delivered_notifications.iter().any(|kind| kind == "notice")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        for kind in ["device", "security", "notice"] {
            assert!(
                delivered_notifications.iter().any(|delivered| delivered == kind),
                "the {kind} notification must be delivered through the durable outbox"
            );
        }

        let rotation_id = Uuid::new_v4();
        let rotation_context = format!("amethys/account/mail-outbox/v1/{rotation_id}");
        let rotation_token = format!("am_pw_{}", "B".repeat(43));
        let (retiring_mail_version, retiring_mail_ciphertext) = old_mail_key_ring
            .encrypt_with_context(rotation_context.as_bytes(), rotation_token.as_bytes())
            .expect("encrypt queued proof with retiring mail key");
        sqlx::query(
            "INSERT INTO account_mail_outbox \
             (id, account_id, message_kind, recipient_normalized, encryption_key_version, \
              encrypted_token, proof_expires_at) \
             VALUES ($1, $2, 'password_reset', $3, $4, $5, NOW() + INTERVAL '1 hour')",
        )
        .bind(rotation_id)
        .bind(account_id)
        .bind(&email)
        .bind(retiring_mail_version)
        .bind(retiring_mail_ciphertext)
        .execute(&pool)
        .await
        .expect("insert old-key outbox fixture");
        let invalid_rotation_id = Uuid::new_v4();
        let invalid_rotation_context =
            format!("amethys/account/mail-outbox/v1/{invalid_rotation_id}");
        let invalid_rotation_token = format!("am_pw_{}", "C".repeat(43));
        let (_, invalid_rotation_ciphertext) = old_mail_key_ring
            .encrypt_with_context(
                invalid_rotation_context.as_bytes(),
                invalid_rotation_token.as_bytes(),
            )
            .expect("encrypt fixture with a deliberately unavailable key version");
        sqlx::query(
            "INSERT INTO account_mail_outbox \
             (id, account_id, message_kind, recipient_normalized, encryption_key_version, \
              encrypted_token, proof_expires_at) \
             VALUES ($1, $2, 'password_reset', $3, 'missing-mail-v0', $4, NOW() + INTERVAL '1 hour')",
        )
        .bind(invalid_rotation_id)
        .bind(account_id)
        .bind(&email)
        .bind(invalid_rotation_ciphertext)
        .execute(&pool)
        .await
        .expect("insert outbox row with unavailable retiring key");

        let rotated_mail = amethys_account_server::key_rotation::rotate_mail_batch(
            &pool,
            &mail_key_ring,
        )
        .await
        .expect("rotate queued mail ciphertext online");
        assert_eq!(rotated_mail.rotated, 1);
        assert_eq!(rotated_mail.failed, 1);
        let (invalid_version, invalid_ciphertext): (String, Option<Vec<u8>>) = sqlx::query_as(
            "SELECT encryption_key_version, encrypted_token FROM account_mail_outbox WHERE id = $1",
        )
        .bind(invalid_rotation_id)
        .fetch_one(&pool)
        .await
        .expect("read row that could not be decrypted");
        assert_eq!(invalid_version, "missing-mail-v0");
        assert!(
            invalid_ciphertext.is_some(),
            "a row without its old key must remain intact for recovery"
        );
        let (active_mail_version, active_mail_ciphertext): (String, Vec<u8>) = sqlx::query_as(
            "SELECT encryption_key_version, encrypted_token FROM account_mail_outbox WHERE id = $1",
        )
        .bind(rotation_id)
        .fetch_one(&pool)
        .await
        .expect("read rotated mail ciphertext");
        assert_eq!(active_mail_version, "mail-e2e-v2");
        let rotated_token = mail_key_ring
            .decrypt_with_context(
                &active_mail_version,
                rotation_context.as_bytes(),
                &active_mail_ciphertext,
            )
            .expect("decrypt rotated mail proof with active key");
        assert_eq!(rotated_token.as_slice(), rotation_token.as_bytes());
        sqlx::query(
            "UPDATE account_mail_outbox SET status = 'delivered', delivered_at = NOW(), \
             encrypted_token = NULL WHERE id = $1",
        )
        .bind(rotation_id)
        .execute(&pool)
        .await
        .expect("close the isolated key-rotation fixture without sending it");

        let expired_id = Uuid::new_v4();
        let expired_context = format!("amethys/account/mail-outbox/v1/{expired_id}");
        let expired_token = format!("am_pw_{}", "A".repeat(43));
        let (mail_key_version, encrypted_token) = mail_key_ring
            .encrypt_with_context(expired_context.as_bytes(), expired_token.as_bytes())
            .expect("encrypt expired outbox proof");
        sqlx::query(
            "INSERT INTO account_mail_outbox \
             (id, account_id, message_kind, recipient_normalized, encryption_key_version, \
              encrypted_token, created_at, proof_expires_at) \
             VALUES ($1, $2, 'password_reset', $3, $4, $5, NOW() - INTERVAL '1 hour', NOW() - INTERVAL '30 minutes')",
        )
        .bind(expired_id)
        .bind(account_id)
        .bind(&email)
        .bind(mail_key_version)
        .bind(encrypted_token)
        .execute(&pool)
        .await
        .expect("insert expired mail outbox fixture");
        let captured_before = mailer.messages.lock().expect("lock captured mail").len();
        amethys_account_server::mail_outbox::deliver_pending_batch(
            &pool,
            &mail_key_ring,
            mailer.as_ref(),
        )
        .await
        .expect("process expired outbox proof");
        let expired_status: (String, Option<Vec<u8>>) = sqlx::query_as(
            "SELECT status, encrypted_token FROM account_mail_outbox WHERE id = $1",
        )
        .bind(expired_id)
        .fetch_one(&pool)
        .await
        .expect("read expired outbox state");
        assert_eq!(expired_status.0, "dead");
        assert!(
            expired_status.1.is_none(),
            "expired proof ciphertext must be erased"
        );
        assert_eq!(
            mailer.messages.lock().expect("lock captured mail").len(),
            captured_before,
            "expired proof must never be delivered"
        );

        sqlx::query("DELETE FROM accounts WHERE email_normalized = $1")
            .bind(&email)
            .execute(&pool)
            .await
            .expect("remove E2E account fixture");
        let remaining_outbox_rows = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM account_mail_outbox WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_one(&pool)
        .await
        .expect("verify account deletion cascades to queued mail");
        assert_eq!(remaining_outbox_rows, 0);
        tokio::fs::remove_dir_all(&asset_root)
            .await
            .expect("remove E2E profile asset directory");
        pool.close().await;
    });
}
