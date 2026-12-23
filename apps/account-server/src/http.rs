//! HTTP boundary for the Amethys account service.
//!
//! Authentication identity is always resolved from a validated bearer token.
//! The HTTP layer never accepts an account ID or MFA timestamp from clients.

use std::{
    collections::{HashMap, VecDeque},
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use data_encoding::BASE64URL_NOPAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tracing::warn;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    auth::{
        login_challenge::{
            LoginTotpFactor, RecoveryLoginSubmission, TotpLoginSubmission,
            begin_totp_login_challenge, list_login_totp_factors, verify_recovery_login_challenge,
            verify_totp_login_challenge,
        },
        login_rate_limit::{LoginAttemptLimiter, LoginRateLimitKeyRing},
        password::{
            PasswordError, change_password as change_account_password, verify_login_password,
        },
        session::{
            SessionError, SessionIdentity, SessionSummary, SessionTokens,
            authenticate_access_token, list_active_sessions, reauthenticate_session_with_totp,
            revoke_current_session, revoke_other_sessions, revoke_session,
            rotate_refresh_token_idempotent,
        },
    },
    mfa::{
        recovery_codes::{RecoveryCodeError, generate_recovery_codes_for_session},
        secret::TotpKeyRing,
    },
    profile_assets::{AssetKind, ProfileAssetStore},
};

const ENDPOINT_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(15 * 60);
const ENDPOINT_RATE_LIMIT_SUBJECT: usize = 8;
const MAX_ENDPOINT_RATE_LIMIT_BUCKETS: usize = 10_000;

#[derive(Clone)]
pub struct AppState {
    database: PgPool,
    mfa_totp_keyring: Option<Arc<TotpKeyRing>>,
    mail_outbox_keyring: Option<Arc<TotpKeyRing>>,
    account_mailer: Option<Arc<dyn crate::mailer::AccountMailDelivery>>,
    endpoint_limiter: LocalEndpointRateLimiter,
    password_login_limiter: Option<LoginAttemptLimiter>,
    webauthn: Option<Arc<webauthn_rs::prelude::Webauthn>>,
    profile_assets: Option<Arc<ProfileAssetStore>>,
}

impl AppState {
    pub fn new(database: PgPool, mfa_totp_keyring: Option<Arc<TotpKeyRing>>) -> Self {
        Self {
            database,
            mfa_totp_keyring,
            mail_outbox_keyring: None,
            account_mailer: None,
            endpoint_limiter: LocalEndpointRateLimiter::default(),
            password_login_limiter: None,
            webauthn: None,
            profile_assets: None,
        }
    }

    /// Configure the mandatory shared PostgreSQL password-login limiter.
    pub fn with_password_login_limiter(
        mut self,
        key_ring: Arc<LoginRateLimitKeyRing>,
        email_limit: u32,
        ip_limit: u32,
    ) -> Self {
        self.password_login_limiter =
            Some(LoginAttemptLimiter::new(key_ring, email_limit, ip_limit));
        self
    }

    /// Override the process-local per-account endpoint guard (primarily for integration tests).
    pub fn with_endpoint_rate_limit(mut self, subject_limit: usize, window: Duration) -> Self {
        self.endpoint_limiter = LocalEndpointRateLimiter::with_limits(subject_limit, window);
        self
    }

    pub fn with_mail_outbox_keyring(mut self, keyring: Option<Arc<TotpKeyRing>>) -> Self {
        self.mail_outbox_keyring = keyring;
        self
    }

    pub fn with_webauthn(mut self, webauthn: Option<Arc<webauthn_rs::prelude::Webauthn>>) -> Self {
        self.webauthn = webauthn;
        self
    }

    pub fn with_profile_asset_store(mut self, store: ProfileAssetStore) -> Self {
        self.profile_assets = Some(Arc::new(store));
        self
    }

    pub fn with_account_mailer(
        mut self,
        account_mailer: Option<Arc<crate::mailer::AccountMailer>>,
    ) -> Self {
        self.account_mailer =
            account_mailer.map(|mailer| mailer as Arc<dyn crate::mailer::AccountMailDelivery>);
        self
    }

    /// Inject an alternate delivery implementation (for example, a test mail sink).
    pub fn with_account_mail_delivery(
        mut self,
        account_mail_delivery: Option<Arc<dyn crate::mailer::AccountMailDelivery>>,
    ) -> Self {
        self.account_mailer = account_mail_delivery;
        self
    }
}

fn kick_mail_outbox(state: &AppState) {
    let (Some(keyring), Some(mailer)) = (
        state.mail_outbox_keyring.as_ref(),
        state.account_mailer.as_ref(),
    ) else {
        return;
    };
    let pool = state.database.clone();
    let keyring = Arc::clone(keyring);
    let mailer = Arc::clone(mailer);
    let _worker = tokio::spawn(async move {
        if crate::mail_outbox::deliver_pending_batch(&pool, &keyring, mailer.as_ref())
            .await
            .is_err()
        {
            warn!("account mail outbox batch failed");
        }
    });
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health/live", get(liveness))
        .route("/health/ready", get(readiness))
        .route("/api/v1/accounts/handles/check", post(check_account_handle))
        .route("/api/v1/accounts", post(register_account))
        .route(
            "/api/v1/accounts/email/resend",
            post(resend_email_verification),
        )
        .route(
            "/api/v1/accounts/password/reset/request",
            post(request_password_reset),
        )
        .route(
            "/api/v1/accounts/password/reset/confirm",
            post(confirm_password_reset),
        )
        .route("/api/v1/accounts/email/verify", post(verify_email))
        .route(
            "/api/v1/accounts/mfa/totp/bootstrap",
            post(renew_initial_totp_bootstrap),
        )
        .route("/api/v1/accounts/mfa/totp/begin", post(begin_initial_totp))
        .route(
            "/api/v1/accounts/mfa/passkey/begin",
            post(begin_initial_passkey),
        )
        .route(
            "/api/v1/accounts/mfa/passkey/finish",
            post(finish_initial_passkey),
        )
        .route(
            "/api/v1/accounts/mfa/totp/confirm",
            post(confirm_initial_totp),
        )
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/mfa/totp/verify", post(verify_totp_login))
        .route(
            "/api/v1/auth/mfa/recovery/verify",
            post(verify_recovery_login),
        )
        .route(
            "/api/v1/auth/mfa/recovery-codes",
            post(regenerate_recovery_codes),
        )
        .route("/api/v1/auth/password/change", post(change_password_http))
        .route(
            "/api/v1/auth/email/change/request",
            post(request_email_change),
        )
        .route(
            "/api/v1/auth/email/change/confirm",
            post(confirm_email_change),
        )
        .route(
            "/api/v1/account/profile",
            get(get_account_profile).patch(update_account_profile),
        )
        .route("/api/v1/account/export", get(export_account_data))
        .route(
            "/api/v1/account/social-profile",
            get(get_social_profile).put(update_social_profile),
        )
        .route(
            "/api/v1/account/game-activity/sessions",
            post(record_game_session),
        )
        .route("/api/v1/account/game-activity", get(get_game_activity))
        .route("/api/v1/profiles/{handle}", get(get_public_social_profile))
        .route(
            "/api/v1/profiles/{handle}/gaming",
            get(get_public_profile_gaming),
        )
        .route(
            "/api/v1/account/social-profile/assets/{kind}",
            put(upload_profile_asset)
                .delete(delete_profile_asset)
                .layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route(
            "/api/v1/profiles/{handle}/assets/{kind}",
            get(get_public_profile_asset),
        )
        .route(
            "/api/v1/account/families",
            get(list_account_families).post(create_account_family),
        )
        .route(
            "/api/v1/account/families/{family_id}/children",
            post(invite_family_child),
        )
        .route(
            "/api/v1/account/families/{family_id}/accept",
            post(accept_family_invitation),
        )
        .route(
            "/api/v1/account/families/{family_id}/decline",
            post(decline_family_invitation),
        )
        .route(
            "/api/v1/account/families/{family_id}/children/{child_account_id}/policy",
            put(update_family_child_policy),
        )
        .route(
            "/api/v1/account/families/{family_id}/children/{child_account_id}",
            delete(remove_family_child),
        )
        .route("/api/v1/account/friends", get(list_account_friends))
        .route(
            "/api/v1/account/friend-requests",
            get(list_account_friend_requests),
        )
        .route(
            "/api/v1/account/friends/{handle}",
            post(request_friend).delete(remove_friend),
        )
        .route(
            "/api/v1/account/friends/{handle}/accept",
            post(accept_friend),
        )
        .route(
            "/api/v1/account/friends/{handle}/decline",
            post(decline_friend_request),
        )
        .route("/api/v1/account/friends/{handle}/block", post(block_friend))
        .route(
            "/api/v1/account/friends/{handle}/unblock",
            post(unblock_friend),
        )
        .route(
            "/api/v1/auth/mfa/totp/reauthenticate",
            post(reauthenticate_totp),
        )
        .route(
            "/api/v1/auth/mfa/totp/enroll/begin",
            post(begin_authenticated_totp_enrollment),
        )
        .route(
            "/api/v1/auth/mfa/totp/enroll/confirm",
            post(confirm_authenticated_totp_enrollment),
        )
        .route(
            "/api/v1/auth/mfa/factors/{credential_id}",
            delete(revoke_mfa_factor),
        )
        .route(
            "/api/v1/auth/mfa/webauthn/enroll/begin",
            post(begin_passkey_enrollment).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/api/v1/auth/mfa/webauthn/enroll/finish",
            post(finish_passkey_enrollment).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route("/api/v1/auth/mfa/webauthn/factors", get(passkey_factors))
        .route(
            "/api/v1/auth/mfa/webauthn/factors/{credential_id}",
            delete(revoke_passkey_factor),
        )
        .route(
            "/api/v1/auth/mfa/webauthn/login/begin",
            post(begin_passkey_login).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/api/v1/auth/mfa/webauthn/login/finish",
            post(finish_passkey_login).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route("/api/v1/auth/mfa/factors", get(mfa_factors))
        .route("/api/v1/auth/refresh", post(refresh))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/sessions", get(sessions))
        .route("/api/v1/sessions/{session_id}", delete(revoke_one_session))
        .route("/api/v1/sessions/revoke-others", post(revoke_others))
        .route("/api/v1/security/events", get(security_events))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn(prevent_api_caching))
        .with_state(state)
}

/// Prevent browsers and intermediary caches from retaining account API data.
async fn prevent_api_caching(request: Request, next: Next) -> Response {
    let path = request.uri().path().to_owned();
    let mut response = next.run(request).await;
    apply_api_cache_policy(&path, response.headers_mut());
    response
}

fn apply_api_cache_policy(path: &str, headers: &mut HeaderMap) {
    if path.starts_with("/api/") {
        headers.insert(
            axum::http::header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        );
    }
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    service: &'static str,
}

async fn liveness() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "alive",
        service: "amethys-account-server",
    })
}

async fn readiness(
    State(state): State<AppState>,
) -> Result<Json<HealthResponse>, (StatusCode, Json<HealthResponse>)> {
    match sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.database)
        .await
    {
        Ok(1) => Ok(Json(HealthResponse {
            status: "ready",
            service: "amethys-account-server",
        })),
        Ok(_) => {
            warn!("database readiness query returned an unexpected value");
            Err((
                StatusCode::SERVICE_UNAVAILABLE,
                Json(HealthResponse {
                    status: "not_ready",
                    service: "amethys-account-server",
                }),
            ))
        }
        Err(_error) => {
            warn!("database readiness check failed");
            Err((
                StatusCode::SERVICE_UNAVAILABLE,
                Json(HealthResponse {
                    status: "not_ready",
                    service: "amethys-account-server",
                }),
            ))
        }
    }
}

#[derive(Deserialize)]
struct RegistrationRequest {
    email: String,
    password: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    handle: Option<String>,
    #[serde(default)]
    first_name: Option<String>,
    #[serde(default)]
    last_name: Option<String>,
    #[serde(default)]
    age_band: Option<String>,
}

#[derive(Deserialize)]
struct EmailResendRequest {
    email: String,
}

#[derive(Serialize)]
struct RegistrationAcceptedResponse {
    status: &'static str,
    message_key: &'static str,
}

fn registration_accepted() -> (StatusCode, Json<RegistrationAcceptedResponse>) {
    (
        StatusCode::ACCEPTED,
        Json(RegistrationAcceptedResponse {
            status: "accepted",
            message_key: "account.verification_if_eligible",
        }),
    )
}

fn password_reset_accepted() -> (StatusCode, Json<RegistrationAcceptedResponse>) {
    (
        StatusCode::ACCEPTED,
        Json(RegistrationAcceptedResponse {
            status: "accepted",
            message_key: "account.password_reset_if_eligible",
        }),
    )
}

#[derive(Deserialize)]
struct HandleAvailabilityRequest {
    handle: String,
}

#[derive(Serialize)]
struct HandleAvailabilityResponse {
    available: bool,
    suggestions: Vec<String>,
}

/// Public handles are discoverable identities, unlike email addresses.
/// This endpoint never returns account IDs or any private account information.
async fn check_account_handle(
    State(state): State<AppState>,
    Json(request): Json<HandleAvailabilityRequest>,
) -> Result<Json<HandleAvailabilityResponse>, ApiError> {
    let handle = request.handle.trim();
    if !valid_social_handle(handle) {
        return Err(ApiError::invalid_registration());
    }
    let normalized = handle.to_ascii_lowercase();
    if !state
        .endpoint_limiter
        .allow(&format!("handle-check:{normalized}"))
    {
        return Err(ApiError::rate_limited());
    }
    let available = !sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM account_profiles WHERE lower(handle) = lower($1))",
    )
    .bind(handle)
    .fetch_one(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;

    // Generate and check the first three suffixes in one query. The previous
    // serial loop could issue up to 99 database round trips for one public
    // availability request when a handle was heavily contested.
    let suggestions = if available {
        Vec::new()
    } else {
        sqlx::query_scalar::<_, String>(
            "SELECT candidate.handle \
             FROM generate_series(1, 99) AS suffix(value) \
             CROSS JOIN LATERAL ( \
                 SELECT left($1, greatest(0, 24 - length('_' || suffix.value::text))) \
                        || '_' || suffix.value::text AS handle \
             ) AS candidate \
             WHERE NOT EXISTS ( \
                 SELECT 1 FROM account_profiles AS profile \
                 WHERE lower(profile.handle) = lower(candidate.handle) \
             ) \
             ORDER BY suffix.value \
             LIMIT 3",
        )
        .bind(handle)
        .fetch_all(&state.database)
        .await
        .map_err(|_| ApiError::internal())?
    };

    Ok(Json(HandleAvailabilityResponse {
        available,
        suggestions,
    }))
}

async fn register_account(
    State(state): State<AppState>,
    Json(request): Json<RegistrationRequest>,
) -> Result<(StatusCode, Json<RegistrationAcceptedResponse>), ApiError> {
    if state.account_mailer.is_none()
        || state.mail_outbox_keyring.is_none()
        || state.mfa_totp_keyring.is_none()
    {
        return Err(ApiError::registration_unavailable());
    }
    let keyring = state.mail_outbox_keyring.as_deref().expect("checked above");
    if request.email.len() > 254 || request.password.len() > 1024 {
        return Err(ApiError::invalid_registration());
    }
    let email = request.email.trim().to_ascii_lowercase();
    if !state.endpoint_limiter.allow(&email) {
        return Err(ApiError::rate_limited());
    }

    let password = Zeroizing::new(request.password);
    let registration = match (
        request.display_name.as_deref(),
        request.handle.as_deref(),
        request.first_name.as_deref(),
        request.last_name.as_deref(),
        request.age_band.as_deref(),
    ) {
        (Some(display_name), Some(handle), Some(first_name), Some(last_name), Some(age_band)) => {
            crate::auth::registration::register_pending_account_with_personal_profile_and_outbox(
                &state.database,
                &email,
                password.as_str(),
                crate::auth::registration::PersonalRegistrationProfile {
                    display_name,
                    handle,
                    first_name,
                    last_name,
                    age_band,
                },
                keyring,
            )
            .await
        }
        (Some(display_name), Some(handle), None, None, None) => {
            crate::auth::registration::register_pending_account_with_profile_and_outbox(
                &state.database,
                &email,
                password.as_str(),
                display_name,
                handle,
                keyring,
            )
            .await
        }
        (None, None, None, None, None) => {
            crate::auth::registration::register_pending_account_with_outbox(
                &state.database,
                &email,
                password.as_str(),
                keyring,
            )
            .await
        }
        _ => return Err(ApiError::invalid_registration()),
    }
    .map_err(map_registration_error)?;

    // Keep the public response identical for known and unknown addresses.
    drop(registration);
    kick_mail_outbox(&state);

    Ok(registration_accepted())
}

async fn resend_email_verification(
    State(state): State<AppState>,
    Json(request): Json<EmailResendRequest>,
) -> Result<(StatusCode, Json<RegistrationAcceptedResponse>), ApiError> {
    if state.account_mailer.is_none() || state.mail_outbox_keyring.is_none() {
        return Err(ApiError::registration_unavailable());
    }
    let keyring = state.mail_outbox_keyring.as_deref().expect("checked above");
    if request.email.len() > 254 {
        return Err(ApiError::invalid_registration());
    }
    let email = request.email.trim().to_ascii_lowercase();
    if !state.endpoint_limiter.allow(&email) {
        return Err(ApiError::rate_limited());
    }

    let registration = crate::auth::registration::resend_email_verification_with_outbox(
        &state.database,
        &email,
        keyring,
    )
    .await
    .map_err(map_registration_error)?;
    drop(registration);
    kick_mail_outbox(&state);

    Ok(registration_accepted())
}

#[derive(Deserialize)]
struct PasswordResetRequest {
    email: String,
}

#[derive(Deserialize)]
struct PasswordResetConfirmRequest {
    token: String,
    new_password: String,
}

/// Always returns the same accepted response for known and unknown addresses.
async fn request_password_reset(
    State(state): State<AppState>,
    Json(request): Json<PasswordResetRequest>,
) -> Result<(StatusCode, Json<RegistrationAcceptedResponse>), ApiError> {
    if state.account_mailer.is_none() || state.mail_outbox_keyring.is_none() {
        return Err(ApiError::registration_unavailable());
    }
    let keyring = state.mail_outbox_keyring.as_deref().expect("checked above");
    if request.email.len() > 254 {
        return Err(ApiError::invalid_registration());
    }
    let email = request.email.trim().to_ascii_lowercase();
    if !state
        .endpoint_limiter
        .allow(&format!("password-reset:{email}"))
    {
        return Err(ApiError::rate_limited());
    }

    let proof = crate::auth::password_reset::request_password_reset_with_outbox(
        &state.database,
        &email,
        keyring,
    )
    .await
    .map_err(map_password_reset_error)?;
    drop(proof);
    kick_mail_outbox(&state);
    Ok(password_reset_accepted())
}

async fn confirm_password_reset(
    State(state): State<AppState>,
    Json(request): Json<PasswordResetConfirmRequest>,
) -> Result<StatusCode, ApiError> {
    if request.token.len() > 64 || request.new_password.len() > 1024 {
        return Err(ApiError::invalid_password());
    }
    let token = Zeroizing::new(request.token);
    let new_password = Zeroizing::new(request.new_password);
    if !state.endpoint_limiter.allow(token.as_str()) {
        return Err(ApiError::rate_limited());
    }

    let reset = crate::auth::password_reset::reset_password(
        &state.database,
        token.as_str(),
        new_password.as_str(),
    )
    .await
    .map_err(map_password_reset_error)?;
    if !reset {
        return Err(ApiError::invalid_credentials());
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct EmailVerificationRequest {
    email: String,
    code: String,
}

#[derive(Serialize)]
struct EmailVerificationResponse {
    onboarding_token: String,
    expires_at_unix: i64,
}

impl Drop for EmailVerificationResponse {
    fn drop(&mut self) {
        self.onboarding_token.zeroize();
    }
}

async fn verify_email(
    State(state): State<AppState>,
    Json(request): Json<EmailVerificationRequest>,
) -> Result<
    (
        StatusCode,
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<EmailVerificationResponse>,
    ),
    ApiError,
> {
    if state.mfa_totp_keyring.is_none() {
        return Err(ApiError::registration_unavailable());
    }
    if request.email.len() > 254
        || request.code.len() != 6
        || !request.code.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(ApiError::invalid_credentials());
    }
    let email = request.email.trim().to_ascii_lowercase();
    if !state.endpoint_limiter.allow(&email) {
        return Err(ApiError::rate_limited());
    }
    let code = Zeroizing::new(request.code);
    let verification = crate::auth::registration::verify_email_token(
        &state.database,
        &email,
        code.as_str(),
        state
            .mail_outbox_keyring
            .as_deref()
            .ok_or_else(ApiError::registration_unavailable)?,
    )
    .await
    .map_err(map_registration_error)?
    .ok_or_else(ApiError::invalid_credentials)?;

    Ok((
        StatusCode::OK,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(EmailVerificationResponse {
            onboarding_token: verification.onboarding_token.to_string(),
            expires_at_unix: verification.expires_at_unix,
        }),
    ))
}

#[derive(Deserialize)]
struct InitialTotpBootstrapRequest {
    email: String,
    password: String,
}

#[derive(Serialize)]
struct InitialTotpBootstrapResponse {
    onboarding_token: String,
    expires_at_unix: i64,
}

async fn renew_initial_totp_bootstrap(
    State(state): State<AppState>,
    Json(request): Json<InitialTotpBootstrapRequest>,
) -> Result<
    (
        StatusCode,
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<InitialTotpBootstrapResponse>,
    ),
    ApiError,
> {
    if state.mfa_totp_keyring.is_none() {
        return Err(ApiError::registration_unavailable());
    }
    if request.email.len() > 254 || request.password.len() > 1024 {
        return Err(ApiError::invalid_registration());
    }
    let email = request.email.trim().to_ascii_lowercase();
    if !state.endpoint_limiter.allow(&email) {
        return Err(ApiError::rate_limited());
    }
    let password = Zeroizing::new(request.password);
    let onboarding = crate::auth::registration::renew_initial_mfa_onboarding(
        &state.database,
        &email,
        password.as_str(),
    )
    .await
    .map_err(map_registration_error)?
    .ok_or_else(ApiError::invalid_credentials)?;

    Ok((
        StatusCode::OK,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(InitialTotpBootstrapResponse {
            onboarding_token: onboarding.onboarding_token.to_string(),
            expires_at_unix: onboarding.expires_at_unix,
        }),
    ))
}

#[derive(Deserialize)]
struct InitialPasskeyBeginRequest {
    onboarding_token: String,
    display_name: String,
}

async fn begin_initial_passkey(
    State(state): State<AppState>,
    Json(request): Json<InitialPasskeyBeginRequest>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<crate::mfa::webauthn::InitialPasskeyEnrollmentStart>,
    ),
    ApiError,
> {
    if request.onboarding_token.len() > 64 || request.display_name.chars().count() > 80 {
        return Err(ApiError::invalid_credentials());
    }
    let webauthn = state
        .webauthn
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;
    let onboarding_token = Zeroizing::new(request.onboarding_token);
    if !state.endpoint_limiter.allow(onboarding_token.as_str()) {
        return Err(ApiError::rate_limited());
    }
    let enrollment = crate::mfa::webauthn::begin_initial_enrollment(
        &state.database,
        webauthn,
        onboarding_token.as_str(),
        &request.display_name,
    )
    .await
    .map_err(map_passkey_error)?;
    Ok(no_store_json(enrollment))
}

#[derive(Deserialize)]
struct InitialPasskeyFinishRequest {
    onboarding_token: String,
    challenge_id: Uuid,
    credential: webauthn_rs::prelude::RegisterPublicKeyCredential,
}

#[derive(Serialize)]
struct InitialPasskeyFinishResponse {
    credential_id: Uuid,
    recovery_codes: Vec<String>,
}

impl Drop for InitialPasskeyFinishResponse {
    fn drop(&mut self) {
        for code in &mut self.recovery_codes {
            code.zeroize();
        }
    }
}

async fn finish_initial_passkey(
    State(state): State<AppState>,
    Json(request): Json<InitialPasskeyFinishRequest>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<InitialPasskeyFinishResponse>,
    ),
    ApiError,
> {
    if request.onboarding_token.len() > 64 {
        return Err(ApiError::invalid_credentials());
    }
    let webauthn = state
        .webauthn
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;
    let onboarding_token = Zeroizing::new(request.onboarding_token);
    if !state.endpoint_limiter.allow(onboarding_token.as_str()) {
        return Err(ApiError::rate_limited());
    }
    let completed = crate::mfa::webauthn::finish_initial_enrollment(
        &state.database,
        webauthn,
        onboarding_token.as_str(),
        crate::mfa::webauthn::InitialPasskeyEnrollmentFinish {
            challenge_id: request.challenge_id,
            credential: request.credential,
        },
    )
    .await
    .map_err(map_passkey_error)?;
    Ok(no_store_json(InitialPasskeyFinishResponse {
        credential_id: completed.credential_id,
        recovery_codes: completed
            .recovery_codes
            .into_iter()
            .map(|code| code.to_string())
            .collect(),
    }))
}

#[derive(Deserialize)]
struct InitialTotpBeginRequest {
    onboarding_token: String,
    display_name: String,
    account_label: String,
}

#[derive(Serialize)]
struct InitialTotpBeginResponse {
    credential_id: Uuid,
    otpauth_uri: String,
    expires_at_unix: i64,
}

impl Drop for InitialTotpBeginResponse {
    fn drop(&mut self) {
        self.otpauth_uri.zeroize();
    }
}

async fn begin_initial_totp(
    State(state): State<AppState>,
    Json(request): Json<InitialTotpBeginRequest>,
) -> Result<
    (
        StatusCode,
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<InitialTotpBeginResponse>,
    ),
    ApiError,
> {
    if request.onboarding_token.len() > 64
        || request.display_name.chars().count() > 80
        || request.account_label.chars().count() > 254
    {
        return Err(ApiError::invalid_credentials());
    }
    let key_ring = state
        .mfa_totp_keyring
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;
    let onboarding_token = Zeroizing::new(request.onboarding_token);
    if !state.endpoint_limiter.allow(onboarding_token.as_str()) {
        return Err(ApiError::rate_limited());
    }
    let enrollment = crate::mfa::onboarding::begin_initial_totp_enrollment(
        &state.database,
        Some(key_ring),
        onboarding_token.as_str(),
        &request.display_name,
        &request.account_label,
    )
    .await
    .map_err(map_onboarding_error)?;

    Ok((
        StatusCode::OK,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(InitialTotpBeginResponse {
            credential_id: enrollment.credential_id,
            otpauth_uri: enrollment.otpauth_uri().to_owned(),
            expires_at_unix: enrollment.expires_at_unix,
        }),
    ))
}

#[derive(Deserialize)]
struct InitialTotpConfirmRequest {
    onboarding_token: String,
    credential_id: Uuid,
    code: String,
}

async fn confirm_initial_totp(
    State(state): State<AppState>,
    Json(request): Json<InitialTotpConfirmRequest>,
) -> Result<StatusCode, ApiError> {
    if request.onboarding_token.len() > 64 || request.code.len() > 8 {
        return Err(ApiError::invalid_credentials());
    }
    let key_ring = state
        .mfa_totp_keyring
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;
    let onboarding_token = Zeroizing::new(request.onboarding_token);
    if !state.endpoint_limiter.allow(onboarding_token.as_str()) {
        return Err(ApiError::rate_limited());
    }
    let code = Zeroizing::new(request.code);
    let confirmed = crate::mfa::onboarding::confirm_initial_totp_enrollment(
        &state.database,
        key_ring,
        onboarding_token.as_str(),
        request.credential_id,
        code.as_str(),
    )
    .await
    .map_err(map_onboarding_error)?;
    if !confirmed {
        return Err(ApiError::invalid_credentials());
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct LoginRequest {
    email: String,
    password: String,
    device_name: Option<String>,
}

#[derive(Serialize)]
struct LoginFactorResponse {
    id: Uuid,
    display_name: String,
}

impl From<LoginTotpFactor> for LoginFactorResponse {
    fn from(value: LoginTotpFactor) -> Self {
        Self {
            id: value.id,
            display_name: value.display_name,
        }
    }
}

#[derive(Serialize)]
struct RecoveryChallengeResponse {
    challenge_id: Uuid,
    pre_auth_session_id: Uuid,
}

#[derive(Serialize)]
struct LoginChallengeResponse {
    challenge_id: Uuid,
    pre_auth_session_id: Uuid,
    pre_auth_token: String,
    expires_at_unix: i64,
    factors: Vec<LoginFactorResponse>,
    recovery_challenge: Option<RecoveryChallengeResponse>,
    #[serde(default)]
    passkey_available: bool,
}

impl Drop for LoginChallengeResponse {
    fn drop(&mut self) {
        self.pre_auth_token.zeroize();
    }
}

async fn login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(request): Json<LoginRequest>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<LoginChallengeResponse>,
    ),
    ApiError,
> {
    // Zeroize the password immediately after deserialization, including every
    // validation, rate-limit, and storage-error early return below.
    let password = Zeroizing::new(request.password);
    if request.email.len() > 254
        || password.is_empty()
        || password.len() > 1024
        || request
            .device_name
            .as_ref()
            .is_some_and(|name| name.chars().count() > 80 || name.chars().any(char::is_control))
    {
        return Err(ApiError::invalid_credentials());
    }

    let email = request.email.trim().to_ascii_lowercase();
    if !email.is_ascii() || !email.contains('@') {
        return Err(ApiError::invalid_credentials());
    }

    let limiter = state
        .password_login_limiter
        .as_ref()
        .ok_or_else(ApiError::login_rate_limit_unavailable)?;
    let allowed = limiter
        .check_and_record(&state.database, &email, &peer.ip().to_string())
        .await
        .map_err(|error| {
            warn!(error = %error, "shared password-login rate limiter unavailable");
            ApiError::login_rate_limit_unavailable()
        })?;
    if !allowed {
        return Err(ApiError::rate_limited());
    }

    let password_authentication = verify_login_password(&state.database, &email, password.as_str())
        .await
        .map_err(map_password_error)?
        .ok_or_else(ApiError::invalid_credentials)?;

    let challenge = begin_totp_login_challenge(&state.database, password_authentication)
        .await
        .map_err(map_login_challenge_error)?;
    let factors = list_login_totp_factors(
        &state.database,
        challenge.challenge_id,
        challenge.pre_auth_session_id,
        challenge.pre_auth_token.as_str(),
    )
    .await
    .map_err(map_login_challenge_error)?;

    // A passkey-only account legitimately has no TOTP factors. The response
    // below advertises passkey availability independently of this list.

    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(LoginChallengeResponse {
            challenge_id: challenge.challenge_id,
            pre_auth_session_id: challenge.pre_auth_session_id,
            pre_auth_token: challenge.pre_auth_token.to_string(),
            expires_at_unix: challenge.expires_at_unix,
            factors: factors.into_iter().map(Into::into).collect(),
            recovery_challenge: challenge.recovery_challenge.map(|recovery| {
                RecoveryChallengeResponse {
                    challenge_id: recovery.challenge_id,
                    pre_auth_session_id: recovery.pre_auth_session_id,
                }
            }),
            passkey_available: if state.webauthn.is_some() {
                sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM webauthn_credentials w \
                     INNER JOIN mfa_credentials m ON m.id = w.mfa_credential_id \
                     WHERE m.account_id = (SELECT account_id FROM mfa_challenges WHERE id = $1) \
                       AND m.kind = 'webauthn' AND m.status = 'active')",
                )
                .bind(challenge.challenge_id)
                .fetch_one(&state.database)
                .await
                .map_err(|_| ApiError::internal())?
            } else {
                false
            },
        }),
    ))
}

#[derive(Deserialize)]
struct TotpLoginRequest {
    challenge_id: Uuid,
    pre_auth_session_id: Uuid,
    pre_auth_token: String,
    factor_id: Uuid,
    code: String,
    device_name: Option<String>,
}

async fn verify_totp_login(
    State(state): State<AppState>,
    Json(request): Json<TotpLoginRequest>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<TokenResponse>,
    ),
    ApiError,
> {
    let key_ring = state
        .mfa_totp_keyring
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;

    if request.pre_auth_token.len() > 64
        || request.code.len() > 8
        || request
            .device_name
            .as_ref()
            .is_some_and(|name| name.chars().count() > 80 || name.chars().any(char::is_control))
    {
        return Err(ApiError::invalid_credentials());
    }

    let pre_auth_token = Zeroizing::new(request.pre_auth_token);
    let tokens = verify_totp_login_challenge(
        &state.database,
        key_ring,
        TotpLoginSubmission {
            challenge_id: request.challenge_id,
            pre_auth_session_id: request.pre_auth_session_id,
            pre_auth_token: pre_auth_token.as_str(),
            factor_id: request.factor_id,
            submitted_code: request.code.as_str(),
            device_name: request.device_name.as_deref(),
        },
    )
    .await
    .map_err(map_login_challenge_error)?
    .ok_or_else(ApiError::invalid_credentials)?;

    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(TokenResponse::from(tokens)),
    ))
}

#[derive(Deserialize)]
struct RecoveryLoginRequest {
    challenge_id: Uuid,
    pre_auth_session_id: Uuid,
    pre_auth_token: String,
    code: String,
    device_name: Option<String>,
}

async fn verify_recovery_login(
    State(state): State<AppState>,
    Json(request): Json<RecoveryLoginRequest>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<TokenResponse>,
    ),
    ApiError,
> {
    if request.pre_auth_token.len() > 64
        || request.code.len() > 32
        || request
            .device_name
            .as_ref()
            .is_some_and(|name| name.chars().count() > 80 || name.chars().any(char::is_control))
    {
        return Err(ApiError::invalid_credentials());
    }

    let pre_auth_token = Zeroizing::new(request.pre_auth_token);
    let code = Zeroizing::new(request.code);
    if !state
        .endpoint_limiter
        .allow(&request.challenge_id.to_string())
    {
        return Err(ApiError::rate_limited());
    }

    let tokens = verify_recovery_login_challenge(
        &state.database,
        RecoveryLoginSubmission {
            challenge_id: request.challenge_id,
            pre_auth_session_id: request.pre_auth_session_id,
            pre_auth_token: pre_auth_token.as_str(),
            submitted_code: code.as_str(),
            device_name: request.device_name.as_deref(),
        },
    )
    .await
    .map_err(map_login_challenge_error)?
    .ok_or_else(ApiError::invalid_credentials)?;

    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(TokenResponse::from(tokens)),
    ))
}

#[derive(Serialize)]
struct RecoveryCodesResponse {
    codes: Vec<String>,
}

impl Drop for RecoveryCodesResponse {
    fn drop(&mut self) {
        for code in &mut self.codes {
            code.zeroize();
        }
    }
}

async fn regenerate_recovery_codes(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<RecoveryCodesResponse>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("recovery-codes:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }

    let codes = generate_recovery_codes_for_session(
        &state.database,
        identity.account_id,
        identity.session_id,
    )
    .await
    .map_err(map_recovery_code_error)?;

    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(RecoveryCodesResponse {
            codes: codes.iter().map(|code| code.to_string()).collect(),
        }),
    ))
}

#[derive(Deserialize)]
struct ChangePasswordRequest {
    current_password: String,
    new_password: String,
}

async fn change_password_http(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ChangePasswordRequest>,
) -> Result<StatusCode, ApiError> {
    // Wrap secrets immediately after JSON deserialization so every early
    // return (validation, authentication, or rate limiting) zeroizes them.
    let current_password = Zeroizing::new(request.current_password);
    let new_password = Zeroizing::new(request.new_password);
    if current_password.is_empty() || current_password.len() > 1024 || new_password.len() > 1024 {
        return Err(ApiError::invalid_password());
    }

    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("password-change:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    change_account_password(
        &state.database,
        identity.account_id,
        current_password.as_str(),
        new_password.as_str(),
        identity.session_id,
    )
    .await
    .map_err(map_password_change_error)?;

    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct EmailChangeRequest {
    new_email: String,
}

#[derive(Deserialize)]
struct EmailChangeConfirmRequest {
    token: String,
}

#[derive(Serialize)]
struct EmailChangeAcceptedResponse {
    status: &'static str,
    message_key: &'static str,
}

async fn request_email_change(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<EmailChangeRequest>,
) -> Result<
    (
        StatusCode,
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<EmailChangeAcceptedResponse>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !crate::mfa::has_recent_mfa_reauthentication(identity.mfa_authenticated_at_unix) {
        return Err(ApiError::recent_mfa_required());
    }
    if state.account_mailer.is_none() || state.mail_outbox_keyring.is_none() {
        return Err(ApiError::registration_unavailable());
    }
    let keyring = state.mail_outbox_keyring.as_deref().expect("checked above");
    if request.new_email.len() > 254 {
        return Err(ApiError::invalid_registration());
    }
    if !state
        .endpoint_limiter
        .allow(&format!("email-change:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let new_email = request.new_email.trim().to_ascii_lowercase();
    let proof = crate::auth::email_change::begin_email_change_with_outbox(
        &state.database,
        identity.account_id,
        identity.session_id,
        &new_email,
        keyring,
    )
    .await
    .map_err(map_email_change_error)?;
    drop(proof);
    kick_mail_outbox(&state);
    Ok((
        StatusCode::ACCEPTED,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(EmailChangeAcceptedResponse {
            status: "accepted",
            message_key: "account.email_change_if_available",
        }),
    ))
}

async fn confirm_email_change(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<EmailChangeConfirmRequest>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        StatusCode,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !crate::mfa::has_recent_mfa_reauthentication(identity.mfa_authenticated_at_unix) {
        return Err(ApiError::recent_mfa_required());
    }
    let token = Zeroizing::new(request.token);
    if token.len() > 64 {
        return Err(ApiError::invalid_credentials());
    }
    if !state.endpoint_limiter.allow(token.as_str()) {
        return Err(ApiError::rate_limited());
    }
    let changed = crate::auth::email_change::confirm_email_change(
        &state.database,
        identity.account_id,
        identity.session_id,
        token.as_str(),
    )
    .await
    .map_err(map_email_change_error)?;
    if !changed {
        return Err(ApiError::invalid_credentials());
    }
    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        StatusCode::NO_CONTENT,
    ))
}

#[derive(Serialize)]
struct AccountProfileResponse {
    email: String,
    display_name: Option<String>,
    created_at_unix: i64,
}

#[derive(Deserialize)]
struct UpdateAccountProfileRequest {
    display_name: String,
}

#[derive(Serialize)]
struct SocialProfileResponse {
    handle: String,
    display_name: Option<String>,
    bio: String,
    avatar_asset_key: Option<String>,
    banner_asset_key: Option<String>,
    profile_visibility: String,
    activity_visibility: String,
    show_presence: bool,
    show_game_activity: bool,
    preferred_locale: Option<String>,
    created_at_unix: i64,
    updated_at_unix: i64,
}

#[derive(Deserialize)]
struct UpdateSocialProfileRequest {
    handle: String,
    bio: String,
    profile_visibility: String,
    activity_visibility: String,
    show_presence: bool,
    show_game_activity: bool,
    preferred_locale: Option<String>,
}

fn valid_email_locale(value: &str) -> bool {
    matches!(
        value,
        "fr-FR"
            | "fr-BE"
            | "fr-CH"
            | "fr-CA"
            | "en-US"
            | "en-GB"
            | "en-CA"
            | "es-ES"
            | "es-MX"
            | "de-DE"
            | "de-CH"
            | "it-IT"
            | "pt-BR"
    )
}

fn valid_social_handle(handle: &str) -> bool {
    (3..=24).contains(&handle.chars().count())
        && handle
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn valid_visibility(value: &str) -> bool {
    matches!(value, "public" | "friends" | "private")
}

async fn get_social_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<SocialProfileResponse>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    let row = sqlx::query(
        "SELECT p.handle, a.display_name, p.bio, p.avatar_asset_key, p.banner_asset_key, \
         p.profile_visibility, p.activity_visibility, p.show_presence, p.show_game_activity, p.preferred_locale, \
         FLOOR(EXTRACT(EPOCH FROM p.created_at))::BIGINT AS created_at_unix, \
         FLOOR(EXTRACT(EPOCH FROM p.updated_at))::BIGINT AS updated_at_unix \
         FROM account_profiles p JOIN accounts a ON a.id = p.account_id \
         WHERE p.account_id = $1 AND a.status = 'active'",
    )
    .bind(identity.account_id)
    .fetch_one(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;
    use sqlx::Row;
    let profile = SocialProfileResponse {
        handle: row.try_get("handle").map_err(|_| ApiError::internal())?,
        display_name: row
            .try_get("display_name")
            .map_err(|_| ApiError::internal())?,
        bio: row.try_get("bio").map_err(|_| ApiError::internal())?,
        avatar_asset_key: row
            .try_get("avatar_asset_key")
            .map_err(|_| ApiError::internal())?,
        banner_asset_key: row
            .try_get("banner_asset_key")
            .map_err(|_| ApiError::internal())?,
        profile_visibility: row
            .try_get("profile_visibility")
            .map_err(|_| ApiError::internal())?,
        activity_visibility: row
            .try_get("activity_visibility")
            .map_err(|_| ApiError::internal())?,
        show_presence: row
            .try_get("show_presence")
            .map_err(|_| ApiError::internal())?,
        show_game_activity: row
            .try_get("show_game_activity")
            .map_err(|_| ApiError::internal())?,
        preferred_locale: Some(
            row.try_get("preferred_locale")
                .map_err(|_| ApiError::internal())?,
        ),
        created_at_unix: row
            .try_get("created_at_unix")
            .map_err(|_| ApiError::internal())?,
        updated_at_unix: row
            .try_get("updated_at_unix")
            .map_err(|_| ApiError::internal())?,
    };
    Ok(no_store_json(profile))
}

async fn update_social_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpdateSocialProfileRequest>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !valid_social_handle(&request.handle)
        || request.bio.chars().count() > 280
        || request.bio.chars().any(char::is_control)
        || !valid_visibility(&request.profile_visibility)
        || !valid_visibility(&request.activity_visibility)
        || request
            .preferred_locale
            .as_deref()
            .is_some_and(|locale| !valid_email_locale(locale))
    {
        return Err(ApiError::invalid_registration());
    }
    if !state
        .endpoint_limiter
        .allow(&format!("social-profile:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let mut tx = state
        .database
        .begin()
        .await
        .map_err(|_| ApiError::internal())?;
    let current = sqlx::query_scalar::<_, String>(
        "SELECT handle FROM account_profiles WHERE account_id = $1 FOR UPDATE",
    )
    .bind(identity.account_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    let handle_changed = !current.eq_ignore_ascii_case(&request.handle);
    if handle_changed {
        let allowed = sqlx::query_scalar::<_, bool>(
            "SELECT last_handle_changed_at IS NULL OR last_handle_changed_at < NOW() - INTERVAL '30 days' \
             FROM account_profiles WHERE account_id = $1",
        )
        .bind(identity.account_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| ApiError::internal())?;
        if !allowed {
            tx.rollback().await.map_err(|_| ApiError::internal())?;
            return Err(ApiError::conflict());
        }
    }
    let result = sqlx::query(
        "UPDATE account_profiles SET handle = $2, bio = $3, profile_visibility = $4, \
         activity_visibility = $5, show_presence = $6, show_game_activity = $7, \
         preferred_locale = COALESCE($9, preferred_locale), \
         last_handle_changed_at = CASE WHEN $8 THEN NOW() ELSE last_handle_changed_at END, \
         updated_at = NOW() WHERE account_id = $1",
    )
    .bind(identity.account_id)
    .bind(request.handle.trim())
    .bind(request.bio.trim())
    .bind(&request.profile_visibility)
    .bind(&request.activity_visibility)
    .bind(request.show_presence)
    .bind(request.show_game_activity)
    .bind(handle_changed)
    .bind(request.preferred_locale.as_deref())
    .execute(&mut *tx)
    .await;
    if let Err(error) = result {
        tx.rollback().await.map_err(|_| ApiError::internal())?;
        if let sqlx::Error::Database(db) = error
            && db.code().as_deref() == Some("23505")
        {
            return Err(ApiError::conflict());
        }
        return Err(ApiError::internal());
    }
    sqlx::query(
        "INSERT INTO security_events (id, account_id, event_type) \
         VALUES ($1, $2, 'account.social_profile.updated')",
    )
    .bind(Uuid::new_v4())
    .bind(identity.account_id)
    .execute(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;
    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct RecordGameSessionRequest {
    session_id: Uuid,
    external_game_id: String,
    game_title: String,
    started_at_unix: i64,
    ended_at_unix: i64,
}

#[derive(Serialize)]
struct GameActivityResponse {
    external_game_id: String,
    game_title: String,
    total_play_seconds: i64,
    first_played_at_unix: Option<i64>,
    last_played_at_unix: Option<i64>,
    updated_at_unix: i64,
}

async fn record_game_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RecordGameSessionRequest>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    let game_id = request.external_game_id.trim();
    let title = request.game_title.trim();
    let duration = request
        .ended_at_unix
        .saturating_sub(request.started_at_unix);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| ApiError::internal())?
        .as_secs() as i64;

    if request.session_id.is_nil()
        || game_id.is_empty()
        || game_id.len() > 256
        || game_id.chars().any(char::is_control)
        || title.is_empty()
        || title.chars().count() > 200
        || title.chars().any(char::is_control)
        || request.started_at_unix <= 0
        || request.ended_at_unix <= request.started_at_unix
        || duration > 86_400
        || request.ended_at_unix > now.saturating_add(300)
    {
        return Err(ApiError::invalid_registration());
    }
    if !state
        .endpoint_limiter
        .allow(&format!("game-session:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }

    let mut tx = state
        .database
        .begin()
        .await
        .map_err(|_| ApiError::internal())?;
    let inserted = sqlx::query(
        "INSERT INTO account_game_sessions
         (id, account_id, source, external_game_id, game_title_snapshot,
          started_at, ended_at, duration_seconds)
         VALUES ($1, $2, 'amethys', $3, $4, to_timestamp($5), to_timestamp($6), $7)
         ON CONFLICT (account_id, id) DO NOTHING
         RETURNING id",
    )
    .bind(request.session_id)
    .bind(identity.account_id)
    .bind(game_id)
    .bind(title)
    .bind(request.started_at_unix)
    .bind(request.ended_at_unix)
    .bind(duration)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;

    if inserted.is_none() {
        let existing = sqlx::query_as::<_, (String, String, i64, i64)>(
            "SELECT external_game_id, game_title_snapshot,
                    FLOOR(EXTRACT(EPOCH FROM started_at))::BIGINT,
                    FLOOR(EXTRACT(EPOCH FROM ended_at))::BIGINT
             FROM account_game_sessions WHERE account_id = $1 AND id = $2",
        )
        .bind(identity.account_id)
        .bind(request.session_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| ApiError::internal())?;
        let same = existing.is_some_and(|(stored_id, stored_title, start, end)| {
            stored_id == game_id
                && stored_title == title
                && start == request.started_at_unix
                && end == request.ended_at_unix
        });
        if !same {
            tx.rollback().await.map_err(|_| ApiError::internal())?;
            return Err(ApiError::conflict());
        }
        tx.commit().await.map_err(|_| ApiError::internal())?;
        return Ok(StatusCode::NO_CONTENT);
    }

    sqlx::query(
        "INSERT INTO account_game_activity
         (id, account_id, source, external_game_id, game_title_snapshot,
          total_play_seconds, first_played_at, last_played_at, updated_at)
         VALUES ($1, $2, 'amethys', $3, $4, $5, to_timestamp($6), to_timestamp($7), NOW())
         ON CONFLICT (account_id, source, external_game_id) DO UPDATE SET
            game_title_snapshot = EXCLUDED.game_title_snapshot,
            total_play_seconds = account_game_activity.total_play_seconds + EXCLUDED.total_play_seconds,
            first_played_at = LEAST(account_game_activity.first_played_at, EXCLUDED.first_played_at),
            last_played_at = GREATEST(account_game_activity.last_played_at, EXCLUDED.last_played_at),
            updated_at = NOW()",
    )
    .bind(Uuid::new_v4())
    .bind(identity.account_id)
    .bind(game_id)
    .bind(title)
    .bind(duration)
    .bind(request.started_at_unix)
    .bind(request.ended_at_unix)
    .execute(&mut *tx)
    .await
    .map_err(|_| ApiError::internal())?;

    tx.commit().await.map_err(|_| ApiError::internal())?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_game_activity(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<Vec<GameActivityResponse>>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    use sqlx::Row;
    let rows = sqlx::query(
        "SELECT external_game_id, game_title_snapshot, total_play_seconds,
                FLOOR(EXTRACT(EPOCH FROM first_played_at))::BIGINT AS first_played_at_unix,
                FLOOR(EXTRACT(EPOCH FROM last_played_at))::BIGINT AS last_played_at_unix,
                FLOOR(EXTRACT(EPOCH FROM updated_at))::BIGINT AS updated_at_unix
         FROM account_game_activity
         WHERE account_id = $1 AND source = 'amethys'
         ORDER BY last_played_at DESC NULLS LAST, external_game_id
         LIMIT 100",
    )
    .bind(identity.account_id)
    .fetch_all(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;

    let entries = rows
        .into_iter()
        .map(|row| {
            Ok(GameActivityResponse {
                external_game_id: row
                    .try_get("external_game_id")
                    .map_err(|_| ApiError::internal())?,
                game_title: row
                    .try_get("game_title_snapshot")
                    .map_err(|_| ApiError::internal())?,
                total_play_seconds: row
                    .try_get("total_play_seconds")
                    .map_err(|_| ApiError::internal())?,
                first_played_at_unix: row
                    .try_get("first_played_at_unix")
                    .map_err(|_| ApiError::internal())?,
                last_played_at_unix: row
                    .try_get("last_played_at_unix")
                    .map_err(|_| ApiError::internal())?,
                updated_at_unix: row
                    .try_get("updated_at_unix")
                    .map_err(|_| ApiError::internal())?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(no_store_json(entries))
}

#[derive(Serialize)]
struct PublicProfileGamingResponse {
    game_activity: Vec<GameActivityResponse>,
    achievements: Vec<PublicAchievementResponse>,
}

#[derive(Serialize)]
struct PublicAchievementResponse {
    source: String,
    external_game_id: String,
    achievement_id: String,
    title: String,
    description: Option<String>,
    icon_asset_key: Option<String>,
    progress_current: Option<i64>,
    progress_target: Option<i64>,
    unlocked_at_unix: Option<i64>,
}

async fn get_public_profile_gaming(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handle): Path<String>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<PublicProfileGamingResponse>,
    ),
    ApiError,
> {
    let viewer = authenticated_identity(&state, &headers).await.ok();
    let row = sqlx::query(
        "SELECT p.account_id, p.activity_visibility, p.show_game_activity
         FROM account_profiles p JOIN accounts a ON a.id = p.account_id
         WHERE lower(p.handle) = lower($1) AND a.status = 'active'",
    )
    .bind(handle)
    .fetch_optional(&state.database)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(ApiError::not_found)?;
    use sqlx::Row;
    let owner: Uuid = row
        .try_get("account_id")
        .map_err(|_| ApiError::internal())?;
    let visibility: String = row
        .try_get("activity_visibility")
        .map_err(|_| ApiError::internal())?;
    let show_game_activity: bool = row
        .try_get("show_game_activity")
        .map_err(|_| ApiError::internal())?;
    let is_owner = viewer
        .as_ref()
        .is_some_and(|identity| identity.account_id == owner);
    if !is_owner && account_family_blocks_profile_discovery(&state.database, owner).await? {
        return Err(ApiError::not_found());
    }
    let is_friend = if let Some(identity) = viewer.as_ref() {
        let (low, high) = if identity.account_id < owner {
            (identity.account_id, owner)
        } else {
            (owner, identity.account_id)
        };
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM account_friendships
             WHERE account_low = $1 AND account_high = $2 AND status = 'accepted')",
        )
        .bind(low)
        .bind(high)
        .fetch_one(&state.database)
        .await
        .map_err(|_| ApiError::internal())?
    } else {
        false
    };
    let allowed = is_owner
        || (show_game_activity
            && (visibility == "public" || (visibility == "friends" && is_friend)));
    if !allowed {
        return Err(ApiError::not_found());
    }

    let activity_rows = sqlx::query(
        "SELECT external_game_id, game_title_snapshot, total_play_seconds,
                FLOOR(EXTRACT(EPOCH FROM first_played_at))::BIGINT AS first_played_at_unix,
                FLOOR(EXTRACT(EPOCH FROM last_played_at))::BIGINT AS last_played_at_unix,
                FLOOR(EXTRACT(EPOCH FROM updated_at))::BIGINT AS updated_at_unix
         FROM account_game_activity
         WHERE account_id = $1 AND source = 'amethys'
         ORDER BY last_played_at DESC NULLS LAST, external_game_id
         LIMIT 100",
    )
    .bind(owner)
    .fetch_all(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;
    let game_activity = activity_rows
        .into_iter()
        .map(|row| {
            Ok(GameActivityResponse {
                external_game_id: row
                    .try_get("external_game_id")
                    .map_err(|_| ApiError::internal())?,
                game_title: row
                    .try_get("game_title_snapshot")
                    .map_err(|_| ApiError::internal())?,
                total_play_seconds: row
                    .try_get("total_play_seconds")
                    .map_err(|_| ApiError::internal())?,
                first_played_at_unix: row
                    .try_get("first_played_at_unix")
                    .map_err(|_| ApiError::internal())?,
                last_played_at_unix: row
                    .try_get("last_played_at_unix")
                    .map_err(|_| ApiError::internal())?,
                updated_at_unix: row
                    .try_get("updated_at_unix")
                    .map_err(|_| ApiError::internal())?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    let achievement_rows = sqlx::query(
        "SELECT source, external_game_id, external_achievement_id, title_snapshot,
                description_snapshot, icon_asset_key, progress_current, progress_target,
                FLOOR(EXTRACT(EPOCH FROM unlocked_at))::BIGINT AS unlocked_at_unix
         FROM account_game_achievements
         WHERE account_id = $1
         ORDER BY unlocked_at DESC NULLS LAST, title_snapshot
         LIMIT 500",
    )
    .bind(owner)
    .fetch_all(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;
    let achievements = achievement_rows
        .into_iter()
        .map(|row| {
            Ok(PublicAchievementResponse {
                source: row.try_get("source").map_err(|_| ApiError::internal())?,
                external_game_id: row
                    .try_get("external_game_id")
                    .map_err(|_| ApiError::internal())?,
                achievement_id: row
                    .try_get("external_achievement_id")
                    .map_err(|_| ApiError::internal())?,
                title: row
                    .try_get("title_snapshot")
                    .map_err(|_| ApiError::internal())?,
                description: row
                    .try_get("description_snapshot")
                    .map_err(|_| ApiError::internal())?,
                icon_asset_key: row
                    .try_get("icon_asset_key")
                    .map_err(|_| ApiError::internal())?,
                progress_current: row
                    .try_get("progress_current")
                    .map_err(|_| ApiError::internal())?,
                progress_target: row
                    .try_get("progress_target")
                    .map_err(|_| ApiError::internal())?,
                unlocked_at_unix: row
                    .try_get("unlocked_at_unix")
                    .map_err(|_| ApiError::internal())?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(no_store_json(PublicProfileGamingResponse {
        game_activity,
        achievements,
    }))
}

async fn get_public_social_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handle): Path<String>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<SocialProfileResponse>,
    ),
    ApiError,
> {
    let viewer = authenticated_identity(&state, &headers).await.ok();
    let row = sqlx::query(
        "SELECT p.account_id, p.handle, a.display_name, p.bio, p.avatar_asset_key, p.banner_asset_key, \
         p.profile_visibility, p.activity_visibility, p.show_presence, p.show_game_activity, \
         FLOOR(EXTRACT(EPOCH FROM p.created_at))::BIGINT AS created_at_unix, \
         FLOOR(EXTRACT(EPOCH FROM p.updated_at))::BIGINT AS updated_at_unix \
         FROM account_profiles p JOIN accounts a ON a.id = p.account_id \
         WHERE lower(p.handle) = lower($1) AND a.status = 'active'",
    )
    .bind(handle)
    .fetch_optional(&state.database)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(ApiError::invalid_credentials)?;
    use sqlx::Row;
    let owner: Uuid = row
        .try_get("account_id")
        .map_err(|_| ApiError::internal())?;
    let visibility: String = row
        .try_get("profile_visibility")
        .map_err(|_| ApiError::internal())?;
    let is_owner = viewer
        .as_ref()
        .is_some_and(|identity| identity.account_id == owner);
    if !is_owner && account_family_blocks_profile_discovery(&state.database, owner).await? {
        return Err(ApiError::not_found());
    }
    let is_friend = if let Some(identity) = viewer.as_ref() {
        let (low, high) = if identity.account_id < owner {
            (identity.account_id, owner)
        } else {
            (owner, identity.account_id)
        };
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM account_friendships WHERE account_low = $1 AND account_high = $2 AND status = 'accepted')",
        )
        .bind(low).bind(high).fetch_one(&state.database).await.map_err(|_| ApiError::internal())?
    } else {
        false
    };
    if !is_owner && !(visibility == "public" || (visibility == "friends" && is_friend)) {
        return Err(ApiError::invalid_credentials());
    }
    let profile = SocialProfileResponse {
        handle: row.try_get("handle").map_err(|_| ApiError::internal())?,
        display_name: row
            .try_get("display_name")
            .map_err(|_| ApiError::internal())?,
        bio: row.try_get("bio").map_err(|_| ApiError::internal())?,
        avatar_asset_key: row
            .try_get("avatar_asset_key")
            .map_err(|_| ApiError::internal())?,
        banner_asset_key: row
            .try_get("banner_asset_key")
            .map_err(|_| ApiError::internal())?,
        profile_visibility: visibility,
        activity_visibility: row
            .try_get("activity_visibility")
            .map_err(|_| ApiError::internal())?,
        show_presence: row
            .try_get("show_presence")
            .map_err(|_| ApiError::internal())?,
        show_game_activity: row
            .try_get("show_game_activity")
            .map_err(|_| ApiError::internal())?,
        preferred_locale: None,
        created_at_unix: row
            .try_get("created_at_unix")
            .map_err(|_| ApiError::internal())?,
        updated_at_unix: row
            .try_get("updated_at_unix")
            .map_err(|_| ApiError::internal())?,
    };
    Ok(no_store_json(profile))
}

#[derive(Serialize)]
struct ProfileAssetUploadResponse {
    asset_key: String,
}

async fn upload_profile_asset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(kind): Path<String>,
    body: Bytes,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<ProfileAssetUploadResponse>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    let kind = AssetKind::parse(&kind).ok_or_else(ApiError::invalid_registration)?;
    if body.is_empty() || body.len() > kind.max_upload_bytes() {
        return Err(ApiError::invalid_registration());
    }
    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(ApiError::invalid_registration)?;
    let store = state
        .profile_assets
        .as_ref()
        .ok_or_else(ApiError::internal)?;
    if !state
        .endpoint_limiter
        .allow(&format!("profile-asset:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }

    let new_key = store
        .put(kind, body.to_vec(), content_type)
        .await
        .map_err(|_| ApiError::invalid_registration())?;

    let mut tx = match state.database.begin().await {
        Ok(tx) => tx,
        Err(_) => {
            let _ = store.remove(kind, &new_key).await;
            return Err(ApiError::internal());
        }
    };
    let old_key =
        match kind {
            AssetKind::Avatar => sqlx::query_scalar::<_, Option<String>>(
                "SELECT avatar_asset_key FROM account_profiles WHERE account_id = $1 FOR UPDATE",
            )
            .bind(identity.account_id)
            .fetch_one(&mut *tx)
            .await,
            AssetKind::Banner => sqlx::query_scalar::<_, Option<String>>(
                "SELECT banner_asset_key FROM account_profiles WHERE account_id = $1 FOR UPDATE",
            )
            .bind(identity.account_id)
            .fetch_one(&mut *tx)
            .await,
        };
    let old_key = match old_key {
        Ok(key) => key,
        Err(_) => {
            let _ = store.remove(kind, &new_key).await;
            return Err(ApiError::internal());
        }
    };
    let update = match kind {
        AssetKind::Avatar => {
            sqlx::query(
                "UPDATE account_profiles SET avatar_asset_key = $2, updated_at = NOW() WHERE account_id = $1",
            )
            .bind(identity.account_id)
            .bind(&new_key)
            .execute(&mut *tx)
            .await
        }
        AssetKind::Banner => {
            sqlx::query(
                "UPDATE account_profiles SET banner_asset_key = $2, updated_at = NOW() WHERE account_id = $1",
            )
            .bind(identity.account_id)
            .bind(&new_key)
            .execute(&mut *tx)
            .await
        }
    };
    if update.is_err() {
        let _ = tx.rollback().await;
        let _ = store.remove(kind, &new_key).await;
        return Err(ApiError::internal());
    }
    let event_result =
        sqlx::query("INSERT INTO security_events (id, account_id, event_type) VALUES ($1, $2, $3)")
            .bind(Uuid::new_v4())
            .bind(identity.account_id)
            .bind(match kind {
                AssetKind::Avatar => "account.social_profile.avatar_updated",
                AssetKind::Banner => "account.social_profile.banner_updated",
            })
            .execute(&mut *tx)
            .await;
    if event_result.is_err() {
        let _ = tx.rollback().await;
        let _ = store.remove(kind, &new_key).await;
        return Err(ApiError::internal());
    }
    if tx.commit().await.is_err() {
        // Commit outcome may be ambiguous after a connection loss. Keep the new
        // asset rather than risk deleting a file the database now references.
        return Err(ApiError::internal());
    }
    if let Some(old_key) = old_key {
        let _ = store.remove(kind, &old_key).await;
    }

    Ok(no_store_json(ProfileAssetUploadResponse {
        asset_key: new_key,
    }))
}

async fn delete_profile_asset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(kind): Path<String>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    let kind = AssetKind::parse(&kind).ok_or_else(ApiError::not_found)?;
    let store = state
        .profile_assets
        .as_ref()
        .ok_or_else(ApiError::internal)?;
    if !state
        .endpoint_limiter
        .allow(&format!("profile-asset:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }

    let mut tx = state
        .database
        .begin()
        .await
        .map_err(|_| ApiError::internal())?;
    let old_key =
        match kind {
            AssetKind::Avatar => sqlx::query_scalar::<_, Option<String>>(
                "SELECT avatar_asset_key FROM account_profiles WHERE account_id = $1 FOR UPDATE",
            )
            .bind(identity.account_id)
            .fetch_one(&mut *tx)
            .await,
            AssetKind::Banner => sqlx::query_scalar::<_, Option<String>>(
                "SELECT banner_asset_key FROM account_profiles WHERE account_id = $1 FOR UPDATE",
            )
            .bind(identity.account_id)
            .fetch_one(&mut *tx)
            .await,
        }
        .map_err(|_| ApiError::internal())?;

    let update = match kind {
        AssetKind::Avatar => sqlx::query(
            "UPDATE account_profiles SET avatar_asset_key = NULL, updated_at = NOW() WHERE account_id = $1",
        )
        .bind(identity.account_id)
        .execute(&mut *tx)
        .await,
        AssetKind::Banner => sqlx::query(
            "UPDATE account_profiles SET banner_asset_key = NULL, updated_at = NOW() WHERE account_id = $1",
        )
        .bind(identity.account_id)
        .execute(&mut *tx)
        .await,
    };
    if update.is_err() {
        let _ = tx.rollback().await;
        return Err(ApiError::internal());
    }
    let event_result =
        sqlx::query("INSERT INTO security_events (id, account_id, event_type) VALUES ($1, $2, $3)")
            .bind(Uuid::new_v4())
            .bind(identity.account_id)
            .bind(match kind {
                AssetKind::Avatar => "account.social_profile.avatar_deleted",
                AssetKind::Banner => "account.social_profile.banner_deleted",
            })
            .execute(&mut *tx)
            .await;
    if event_result.is_err() {
        let _ = tx.rollback().await;
        return Err(ApiError::internal());
    }
    if tx.commit().await.is_err() {
        // Preserve the file when commit status is ambiguous.
        return Err(ApiError::internal());
    }
    if let Some(old_key) = old_key {
        let _ = store.remove(kind, &old_key).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn get_public_profile_asset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((handle, kind)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let kind = AssetKind::parse(&kind).ok_or_else(ApiError::not_found)?;
    let viewer = authenticated_identity(&state, &headers).await.ok();
    let row = sqlx::query(
        "SELECT p.account_id, p.profile_visibility, p.avatar_asset_key, p.banner_asset_key \
         FROM account_profiles p JOIN accounts a ON a.id = p.account_id \
         WHERE lower(p.handle) = lower($1) AND a.status = 'active'",
    )
    .bind(handle)
    .fetch_optional(&state.database)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(ApiError::not_found)?;
    use sqlx::Row;
    let owner: Uuid = row
        .try_get("account_id")
        .map_err(|_| ApiError::internal())?;
    let visibility: String = row
        .try_get("profile_visibility")
        .map_err(|_| ApiError::internal())?;
    let is_owner = viewer
        .as_ref()
        .is_some_and(|identity| identity.account_id == owner);
    if !is_owner && account_family_blocks_profile_discovery(&state.database, owner).await? {
        return Err(ApiError::not_found());
    }
    let is_friend = if let Some(identity) = viewer.as_ref() {
        let (low, high) = if identity.account_id < owner {
            (identity.account_id, owner)
        } else {
            (owner, identity.account_id)
        };
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM account_friendships \
             WHERE account_low = $1 AND account_high = $2 AND status = 'accepted')",
        )
        .bind(low)
        .bind(high)
        .fetch_one(&state.database)
        .await
        .map_err(|_| ApiError::internal())?
    } else {
        false
    };
    if !is_owner && !(visibility == "public" || (visibility == "friends" && is_friend)) {
        return Err(ApiError::not_found());
    }
    let key: Option<String> = match kind {
        AssetKind::Avatar => row.try_get("avatar_asset_key"),
        AssetKind::Banner => row.try_get("banner_asset_key"),
    }
    .map_err(|_| ApiError::internal())?;
    let key = key.ok_or_else(ApiError::not_found)?;
    let store = state
        .profile_assets
        .as_ref()
        .ok_or_else(ApiError::internal)?;
    let bytes = store
        .read(kind, &key)
        .await
        .map_err(|_| ApiError::not_found())?;
    Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "image/png")
        .header(axum::http::header::CACHE_CONTROL, "private, no-store")
        .header(axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(axum::body::Body::from(bytes))
        .map_err(|_| ApiError::internal())
}

#[derive(Serialize)]
struct FriendSummary {
    handle: String,
    display_name: Option<String>,
    since_unix: i64,
}

async fn list_account_friends(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<Vec<FriendSummary>>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    let rows = sqlx::query(
        "SELECT p.handle, a.display_name, FLOOR(EXTRACT(EPOCH FROM f.responded_at))::BIGINT AS since_unix \
         FROM account_friendships f \
         JOIN account_profiles p ON p.account_id = CASE WHEN f.account_low = $1 THEN f.account_high ELSE f.account_low END \
         JOIN accounts a ON a.id = p.account_id \
         WHERE (f.account_low = $1 OR f.account_high = $1) AND f.status = 'accepted' AND a.status = 'active' \
         ORDER BY f.updated_at DESC LIMIT 500",
    )
    .bind(identity.account_id)
    .fetch_all(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;
    use sqlx::Row;
    let friends = rows
        .into_iter()
        .map(|row| {
            Ok(FriendSummary {
                handle: row.try_get("handle").map_err(|_| ApiError::internal())?,
                display_name: row
                    .try_get("display_name")
                    .map_err(|_| ApiError::internal())?,
                since_unix: row
                    .try_get("since_unix")
                    .map_err(|_| ApiError::internal())?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(no_store_json(friends))
}

#[derive(Serialize)]
struct FriendRequestSummary {
    handle: String,
    display_name: Option<String>,
    requested_at_unix: i64,
    requested_by_me: bool,
}

async fn list_account_friend_requests(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<Vec<FriendRequestSummary>>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    let rows = sqlx::query(
        "SELECT p.handle, a.display_name, \
         FLOOR(EXTRACT(EPOCH FROM f.requested_at))::BIGINT AS requested_at_unix, \
         (f.requested_by = $1) AS requested_by_me \
         FROM account_friendships f \
         JOIN account_profiles p ON p.account_id = CASE WHEN f.account_low = $1 THEN f.account_high ELSE f.account_low END \
         JOIN accounts a ON a.id = p.account_id \
         WHERE (f.account_low = $1 OR f.account_high = $1) AND f.status = 'pending' AND a.status = 'active' \
         ORDER BY f.requested_at DESC LIMIT 200",
    )
    .bind(identity.account_id)
    .fetch_all(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;
    use sqlx::Row;
    let requests = rows
        .into_iter()
        .map(|row| {
            Ok(FriendRequestSummary {
                handle: row.try_get("handle").map_err(|_| ApiError::internal())?,
                display_name: row
                    .try_get("display_name")
                    .map_err(|_| ApiError::internal())?,
                requested_at_unix: row
                    .try_get("requested_at_unix")
                    .map_err(|_| ApiError::internal())?,
                requested_by_me: row
                    .try_get("requested_by_me")
                    .map_err(|_| ApiError::internal())?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(no_store_json(requests))
}

async fn account_family_blocks_profile_discovery(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<bool, ApiError> {
    crate::family::blocks_profile_discovery(pool, account_id)
        .await
        .map_err(map_family_error)
}

async fn account_family_blocks_friend_requests(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<bool, ApiError> {
    crate::family::blocks_friend_requests(pool, account_id)
        .await
        .map_err(map_family_error)
}

async fn request_friend(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handle): Path<String>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("social-friends:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let target = sqlx::query_scalar::<_, Uuid>(
        "SELECT p.account_id FROM account_profiles p JOIN accounts a ON a.id = p.account_id \
         WHERE lower(p.handle) = lower($1) AND a.status = 'active'",
    )
    .bind(handle)
    .fetch_optional(&state.database)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(ApiError::invalid_credentials)?;
    if target == identity.account_id {
        return Err(ApiError::conflict());
    }
    if account_family_blocks_friend_requests(&state.database, identity.account_id).await?
        || account_family_blocks_friend_requests(&state.database, target).await?
    {
        return Err(ApiError::forbidden());
    }
    let (low, high) = if identity.account_id < target {
        (identity.account_id, target)
    } else {
        (target, identity.account_id)
    };
    let result = sqlx::query(
        "INSERT INTO account_friendships (account_low, account_high, requested_by, status) \
         VALUES ($1, $2, $3, 'pending') \
         ON CONFLICT (account_low, account_high) DO UPDATE SET status = 'accepted', responded_at = NOW(), updated_at = NOW() \
         WHERE account_friendships.status = 'pending' AND account_friendships.requested_by <> EXCLUDED.requested_by",
    ).bind(low).bind(high).bind(identity.account_id).execute(&state.database).await.map_err(|_| ApiError::internal())?;
    if result.rows_affected() == 0 {
        return Err(ApiError::conflict());
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn accept_friend(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handle): Path<String>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("social-friends:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let target = sqlx::query_scalar::<_, Uuid>(
        "SELECT account_id FROM account_profiles WHERE lower(handle) = lower($1)",
    )
    .bind(handle)
    .fetch_optional(&state.database)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(ApiError::invalid_credentials)?;
    if account_family_blocks_friend_requests(&state.database, identity.account_id).await?
        || account_family_blocks_friend_requests(&state.database, target).await?
    {
        return Err(ApiError::forbidden());
    }
    let (low, high) = if identity.account_id < target {
        (identity.account_id, target)
    } else {
        (target, identity.account_id)
    };
    let result = sqlx::query(
        "UPDATE account_friendships SET status = 'accepted', responded_at = NOW(), updated_at = NOW() \
         WHERE account_low = $1 AND account_high = $2 AND status = 'pending' AND requested_by = $3",
    ).bind(low).bind(high).bind(target).execute(&state.database).await.map_err(|_| ApiError::internal())?;
    if result.rows_affected() != 1 {
        return Err(ApiError::conflict());
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn decline_friend_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handle): Path<String>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("social-friends:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let target = sqlx::query_scalar::<_, Uuid>(
        "SELECT account_id FROM account_profiles WHERE lower(handle) = lower($1)",
    )
    .bind(handle)
    .fetch_optional(&state.database)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(ApiError::invalid_credentials)?;
    let (low, high) = if identity.account_id < target {
        (identity.account_id, target)
    } else {
        (target, identity.account_id)
    };
    let result = sqlx::query(
        "DELETE FROM account_friendships \
         WHERE account_low = $1 AND account_high = $2 \
         AND status = 'pending' AND requested_by = $3",
    )
    .bind(low)
    .bind(high)
    .bind(target)
    .execute(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;
    if result.rows_affected() != 1 {
        return Err(ApiError::conflict());
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_friend(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handle): Path<String>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("social-friends:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let target = sqlx::query_scalar::<_, Uuid>(
        "SELECT account_id FROM account_profiles WHERE lower(handle) = lower($1)",
    )
    .bind(handle)
    .fetch_optional(&state.database)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(ApiError::invalid_credentials)?;
    let (low, high) = if identity.account_id < target {
        (identity.account_id, target)
    } else {
        (target, identity.account_id)
    };
    sqlx::query(
        "DELETE FROM account_friendships WHERE account_low = $1 AND account_high = $2 \
         AND (status = 'accepted' OR (status = 'pending' AND requested_by = $3))",
    )
    .bind(low)
    .bind(high)
    .bind(identity.account_id)
    .execute(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;
    Ok(StatusCode::NO_CONTENT)
}

async fn block_friend(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handle): Path<String>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("social-friends:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let target = sqlx::query_scalar::<_, Uuid>(
        "SELECT account_id FROM account_profiles WHERE lower(handle) = lower($1)",
    )
    .bind(handle)
    .fetch_optional(&state.database)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(ApiError::invalid_credentials)?;
    if target == identity.account_id {
        return Err(ApiError::conflict());
    }
    let (low, high) = if identity.account_id < target {
        (identity.account_id, target)
    } else {
        (target, identity.account_id)
    };
    let result = sqlx::query(
        "INSERT INTO account_friendships (account_low, account_high, requested_by, status, blocked_by, responded_at) \
         VALUES ($1, $2, $3, 'blocked', $3, NOW()) \
         ON CONFLICT (account_low, account_high) DO UPDATE SET status = 'blocked', blocked_by = EXCLUDED.blocked_by, responded_at = NOW(), updated_at = NOW() \
         WHERE account_friendships.status <> 'blocked' OR account_friendships.blocked_by = EXCLUDED.blocked_by",
    )
    .bind(low)
    .bind(high)
    .bind(identity.account_id)
    .execute(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;
    if result.rows_affected() != 1 {
        return Err(ApiError::conflict());
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn unblock_friend(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(handle): Path<String>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("social-friends:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let target = sqlx::query_scalar::<_, Uuid>(
        "SELECT account_id FROM account_profiles WHERE lower(handle) = lower($1)",
    )
    .bind(handle)
    .fetch_optional(&state.database)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(ApiError::invalid_credentials)?;
    let (low, high) = if identity.account_id < target {
        (identity.account_id, target)
    } else {
        (target, identity.account_id)
    };
    sqlx::query("DELETE FROM account_friendships WHERE account_low = $1 AND account_high = $2 AND status = 'blocked' AND blocked_by = $3")
        .bind(low).bind(high).bind(identity.account_id).execute(&state.database).await.map_err(|_| ApiError::internal())?;
    Ok(StatusCode::NO_CONTENT)
}

/// Export the authenticated account's user data without exposing authentication secrets.
async fn export_account_data(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !crate::mfa::has_recent_mfa_reauthentication(identity.mfa_authenticated_at_unix) {
        return Err(ApiError::recent_mfa_required());
    }

    let export = sqlx::query_scalar::<_, serde_json::Value>(
        r#"
        SELECT jsonb_build_object(
            'exported_at_unix', FLOOR(EXTRACT(EPOCH FROM NOW()))::BIGINT,
            'account', (
                SELECT jsonb_build_object(
                    'email', a.email_normalized,
                    'display_name', a.display_name,
                    'first_name', a.first_name,
                    'last_name', a.last_name,
                    'age_band', a.age_band,
                    'created_at_unix', FLOOR(EXTRACT(EPOCH FROM a.created_at))::BIGINT
                )
                FROM accounts a WHERE a.id = $1
            ),
            'social_profile', COALESCE((
                SELECT jsonb_build_object(
                    'handle', p.handle,
                    'bio', p.bio,
                    'profile_visibility', p.profile_visibility,
                    'activity_visibility', p.activity_visibility,
                    'show_presence', p.show_presence,
                    'show_game_activity', p.show_game_activity,
                    'preferred_locale', p.preferred_locale,
                    'created_at_unix', FLOOR(EXTRACT(EPOCH FROM p.created_at))::BIGINT,
                    'updated_at_unix', FLOOR(EXTRACT(EPOCH FROM p.updated_at))::BIGINT
                )
                FROM account_profiles p WHERE p.account_id = $1
            ), 'null'::jsonb),
            'friends', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'handle', p.handle,
                    'display_name', a.display_name,
                    'since_unix', FLOOR(EXTRACT(EPOCH FROM f.responded_at))::BIGINT
                ) ORDER BY f.updated_at DESC)
                FROM account_friendships f
                JOIN account_profiles p
                  ON p.account_id = CASE WHEN f.account_low = $1 THEN f.account_high ELSE f.account_low END
                JOIN accounts a ON a.id = p.account_id
                WHERE (f.account_low = $1 OR f.account_high = $1)
                  AND f.status = 'accepted'
            ), '[]'::jsonb),
            'friend_requests', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'handle', p.handle,
                    'display_name', a.display_name,
                    'requested_at_unix', FLOOR(EXTRACT(EPOCH FROM f.requested_at))::BIGINT,
                    'requested_by_me', f.requested_by = $1
                ) ORDER BY f.requested_at DESC)
                FROM account_friendships f
                JOIN account_profiles p
                  ON p.account_id = CASE WHEN f.account_low = $1 THEN f.account_high ELSE f.account_low END
                JOIN accounts a ON a.id = p.account_id
                WHERE (f.account_low = $1 OR f.account_high = $1)
                  AND f.status = 'pending'
            ), '[]'::jsonb),
            'game_activity', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'source', source,
                    'external_game_id', external_game_id,
                    'canonical_game_id', canonical_game_id,
                    'game_title', game_title_snapshot,
                    'total_play_seconds', total_play_seconds,
                    'first_played_at', first_played_at,
                    'last_played_at', last_played_at
                ) ORDER BY last_played_at DESC NULLS LAST)
                FROM (
                    SELECT * FROM account_game_activity
                    WHERE account_id = $1
                    ORDER BY last_played_at DESC NULLS LAST
                    LIMIT 5000
                ) activity
            ), '[]'::jsonb),
            'game_sessions', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'session_id', id,
                    'source', source,
                    'external_game_id', external_game_id,
                    'game_title', game_title_snapshot,
                    'started_at', started_at,
                    'ended_at', ended_at,
                    'duration_seconds', duration_seconds,
                    'created_at', created_at
                ) ORDER BY ended_at DESC)
                FROM (
                    SELECT * FROM account_game_sessions
                    WHERE account_id = $1
                    ORDER BY ended_at DESC
                    LIMIT 10000
                ) sessions
            ), '[]'::jsonb),
            'achievements', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'source', source,
                    'external_game_id', external_game_id,
                    'achievement_id', external_achievement_id,
                    'canonical_game_id', canonical_game_id,
                    'title', title_snapshot,
                    'description', description_snapshot,
                    'progress_current', progress_current,
                    'progress_target', progress_target,
                    'unlocked_at', unlocked_at
                ) ORDER BY unlocked_at DESC NULLS LAST)
                FROM (
                    SELECT * FROM account_game_achievements
                    WHERE account_id = $1
                    ORDER BY unlocked_at DESC NULLS LAST
                    LIMIT 10000
                ) achievement
            ), '[]'::jsonb),
            'platform_connections', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'provider', provider,
                    'provider_user_id', provider_user_id,
                    'provider_display_name', provider_display_name,
                    'status', status,
                    'connected_at', connected_at,
                    'last_synced_at', last_synced_at,
                    'revoked_at', revoked_at
                ) ORDER BY connected_at DESC)
                FROM account_platform_connections
                WHERE account_id = $1
            ), '[]'::jsonb),
            'mfa_factors', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'kind', kind,
                    'display_name', display_name,
                    'status', status,
                    'created_at', created_at,
                    'verified_at', verified_at,
                    'last_used_at', last_used_at,
                    'revoked_at', revoked_at
                ) ORDER BY created_at)
                FROM mfa_credentials
                WHERE account_id = $1
            ), '[]'::jsonb),
            'sessions', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'session_id', id,
                    'device_name', device_name,
                    'created_at', created_at,
                    'last_seen_at', last_seen_at,
                    'access_expires_at', access_expires_at,
                    'refresh_expires_at', refresh_expires_at,
                    'revoked_at', revoked_at
                ) ORDER BY created_at DESC)
                FROM account_sessions
                WHERE account_id = $1
            ), '[]'::jsonb),
            'session_security_events', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'event_type', event_type,
                    'occurred_at', occurred_at
                ) ORDER BY occurred_at DESC)
                FROM (
                    SELECT event_type, occurred_at
                    FROM account_session_security_events
                    WHERE account_id = $1
                    ORDER BY occurred_at DESC
                    LIMIT 2000
                ) events
            ), '[]'::jsonb),
            'notifications', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'notification_kind', notification_kind,
                    'status', status,
                    'created_at', created_at,
                    'delivered_at', delivered_at
                ) ORDER BY created_at DESC)
                FROM (
                    SELECT notification_kind, status, created_at, delivered_at
                    FROM account_notification_outbox
                    WHERE account_id = $1
                    ORDER BY created_at DESC
                    LIMIT 2000
                ) notifications
            ), '[]'::jsonb),
            'family_memberships', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'family_id', member.family_id,
                    'role', member.role,
                    'status', member.status,
                    'invited_at', member.invited_at,
                    'accepted_at', member.accepted_at,
                    'removed_at', member.removed_at,
                    'policy', (
                        SELECT jsonb_build_object(
                            'maximum_age_category', policy.maximum_age_category,
                            'allow_profile_discovery', policy.allow_profile_discovery,
                            'allow_friend_requests', policy.allow_friend_requests,
                            'allow_chat', policy.allow_chat,
                            'allow_external_connections', policy.allow_external_connections,
                            'allow_mature_content', policy.allow_mature_content,
                            'require_purchase_approval', policy.require_purchase_approval,
                            'updated_at', policy.updated_at
                        )
                        FROM account_family_policies policy
                        WHERE policy.family_id = member.family_id
                          AND policy.child_account_id = member.account_id
                    )
                ) ORDER BY member.created_at)
                FROM account_family_members member
                WHERE member.account_id = $1
            ), '[]'::jsonb),
            'security_events', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'event_type', event_type,
                    'occurred_at', occurred_at
                ) ORDER BY occurred_at DESC)
                FROM (
                    SELECT event_type, occurred_at
                    FROM security_events
                    WHERE account_id = $1
                    ORDER BY occurred_at DESC
                    LIMIT 2000
                ) events
            ), '[]'::jsonb)
        )
        "#,
    )
    .bind(identity.account_id)
    .fetch_one(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;

    Ok(no_store_json(export))
}

async fn get_account_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<AccountProfileResponse>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    let (email, display_name, created_at_unix) =
        crate::auth::email_change::get_profile(&state.database, identity.account_id)
            .await
            .map_err(map_email_change_error)?;
    Ok(no_store_json(AccountProfileResponse {
        email,
        display_name,
        created_at_unix,
    }))
}

async fn update_account_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpdateAccountProfileRequest>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("profile:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    crate::auth::email_change::update_display_name(
        &state.database,
        identity.account_id,
        &request.display_name,
    )
    .await
    .map_err(map_email_change_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct FamilyMemberResponse {
    family_id: Uuid,
    account_id: Uuid,
    handle: Option<String>,
    role: String,
    status: String,
    maximum_age_category: Option<i16>,
    allow_profile_discovery: Option<bool>,
    allow_friend_requests: Option<bool>,
    allow_chat: Option<bool>,
    allow_external_connections: Option<bool>,
    allow_mature_content: Option<bool>,
    require_purchase_approval: Option<bool>,
}

#[derive(Serialize)]
struct CreateFamilyResponse {
    family_id: Uuid,
}

async fn list_account_families(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    use sqlx::Row;
    let identity = authenticated_identity(&state, &headers).await?;
    let rows = sqlx::query(
        "SELECT m.family_id, m.account_id, p.handle, m.role, m.status,
                policy.maximum_age_category, policy.allow_profile_discovery,
                policy.allow_friend_requests, policy.allow_chat,
                policy.allow_external_connections, policy.allow_mature_content,
                policy.require_purchase_approval
         FROM account_family_members mine
         JOIN account_family_members m ON m.family_id = mine.family_id
         LEFT JOIN account_profiles p ON p.account_id = m.account_id
         LEFT JOIN account_family_policies policy
           ON policy.family_id = m.family_id AND policy.child_account_id = m.account_id
         WHERE mine.account_id = $1 AND mine.status IN ('invited', 'active')
           AND m.status IN ('invited', 'active')
         ORDER BY m.family_id, m.role, m.created_at",
    )
    .bind(identity.account_id)
    .fetch_all(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;

    let mut members = Vec::with_capacity(rows.len());
    for row in rows {
        members.push(FamilyMemberResponse {
            family_id: row.try_get("family_id").map_err(|_| ApiError::internal())?,
            account_id: row
                .try_get("account_id")
                .map_err(|_| ApiError::internal())?,
            handle: row.try_get("handle").map_err(|_| ApiError::internal())?,
            role: row.try_get("role").map_err(|_| ApiError::internal())?,
            status: row.try_get("status").map_err(|_| ApiError::internal())?,
            maximum_age_category: row
                .try_get("maximum_age_category")
                .map_err(|_| ApiError::internal())?,
            allow_profile_discovery: row
                .try_get("allow_profile_discovery")
                .map_err(|_| ApiError::internal())?,
            allow_friend_requests: row
                .try_get("allow_friend_requests")
                .map_err(|_| ApiError::internal())?,
            allow_chat: row
                .try_get("allow_chat")
                .map_err(|_| ApiError::internal())?,
            allow_external_connections: row
                .try_get("allow_external_connections")
                .map_err(|_| ApiError::internal())?,
            allow_mature_content: row
                .try_get("allow_mature_content")
                .map_err(|_| ApiError::internal())?,
            require_purchase_approval: row
                .try_get("require_purchase_approval")
                .map_err(|_| ApiError::internal())?,
        });
    }
    Ok(no_store_json(members))
}

async fn create_account_family(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    let family_id = crate::family::create_family(&state.database, identity.account_id)
        .await
        .map_err(map_family_error)?;
    Ok((
        StatusCode::CREATED,
        no_store_json(CreateFamilyResponse { family_id }),
    ))
}

#[derive(Deserialize)]
struct InviteFamilyChildRequest {
    handle: String,
}

async fn invite_family_child(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(family_id): Path<Uuid>,
    Json(request): Json<InviteFamilyChildRequest>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !crate::mfa::has_recent_mfa_reauthentication(identity.mfa_authenticated_at_unix) {
        return Err(ApiError::recent_mfa_required());
    }
    if !state
        .endpoint_limiter
        .allow(&format!("family:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let handle = request.handle.trim();
    if !(3..=24).contains(&handle.len())
        || !handle
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(ApiError::invalid_registration());
    }
    let Some(child_account_id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT account_id FROM account_profiles WHERE lower(handle) = lower($1)",
    )
    .bind(handle)
    .fetch_optional(&state.database)
    .await
    .map_err(|_| ApiError::internal())?
    else {
        // Do not turn the invitation endpoint into an account/handle enumeration oracle.
        return Ok(StatusCode::ACCEPTED);
    };
    match crate::family::invite_child(
        &state.database,
        identity.account_id,
        family_id,
        child_account_id,
    )
    .await
    {
        Ok(())
        | Err(crate::family::FamilyError::NotFound | crate::family::FamilyError::Conflict) => {
            Ok(StatusCode::ACCEPTED)
        }
        Err(error) => Err(map_family_error(error)),
    }
}

async fn accept_family_invitation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(family_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    crate::family::accept_child_invitation(&state.database, identity.account_id, family_id)
        .await
        .map_err(map_family_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn decline_family_invitation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(family_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    crate::family::decline_child_invitation(&state.database, identity.account_id, family_id)
        .await
        .map_err(map_family_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct UpdateFamilyChildPolicyRequest {
    maximum_age_category: i16,
    allow_profile_discovery: bool,
    allow_friend_requests: bool,
    allow_chat: bool,
    allow_external_connections: bool,
    allow_mature_content: bool,
    require_purchase_approval: bool,
}

async fn update_family_child_policy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((family_id, child_account_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<UpdateFamilyChildPolicyRequest>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !crate::mfa::has_recent_mfa_reauthentication(identity.mfa_authenticated_at_unix) {
        return Err(ApiError::recent_mfa_required());
    }
    if !state
        .endpoint_limiter
        .allow(&format!("family:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    crate::family::update_child_policy(
        &state.database,
        identity.account_id,
        family_id,
        child_account_id,
        crate::family::ChildPolicy {
            maximum_age_category: request.maximum_age_category,
            allow_profile_discovery: request.allow_profile_discovery,
            allow_friend_requests: request.allow_friend_requests,
            allow_chat: request.allow_chat,
            allow_external_connections: request.allow_external_connections,
            allow_mature_content: request.allow_mature_content,
            require_purchase_approval: request.require_purchase_approval,
        },
    )
    .await
    .map_err(map_family_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_family_child(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((family_id, child_account_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !crate::mfa::has_recent_mfa_reauthentication(identity.mfa_authenticated_at_unix) {
        return Err(ApiError::recent_mfa_required());
    }
    if !state
        .endpoint_limiter
        .allow(&format!("family:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    crate::family::remove_child(
        &state.database,
        identity.account_id,
        family_id,
        child_account_id,
    )
    .await
    .map_err(map_family_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct RefreshRequest {
    refresh_token: String,
}

#[derive(Serialize)]
struct TokenResponse {
    session_id: Uuid,
    access_token: String,
    refresh_token: String,
    token_type: &'static str,
    access_expires_at_unix: i64,
    refresh_expires_at_unix: i64,
    refresh_request_id: Uuid,
}

impl Drop for TokenResponse {
    fn drop(&mut self) {
        self.access_token.zeroize();
        self.refresh_token.zeroize();
    }
}

impl From<SessionTokens> for TokenResponse {
    fn from(tokens: SessionTokens) -> Self {
        Self {
            session_id: tokens.session_id,
            access_token: tokens.access_token.to_string(),
            refresh_token: tokens.refresh_token.to_string(),
            token_type: "Bearer",
            access_expires_at_unix: tokens.access_expires_at_unix,
            refresh_expires_at_unix: tokens.refresh_expires_at_unix,
            refresh_request_id: tokens.refresh_request_id,
        }
    }
}

async fn refresh(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RefreshRequest>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<TokenResponse>,
    ),
    ApiError,
> {
    if request.refresh_token.len() > 64 {
        return Err(ApiError::unauthorized());
    }
    let request_id = headers
        .get("Idempotency-Key")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
        .filter(|value| !value.is_nil())
        .ok_or_else(ApiError::unauthorized)?;
    let key_ring = state
        .mfa_totp_keyring
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;
    let refresh_token = Zeroizing::new(request.refresh_token);
    let tokens = rotate_refresh_token_idempotent(
        &state.database,
        key_ring,
        refresh_token.as_str(),
        request_id,
    )
    .await
    .map_err(map_session_error)?;
    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(TokenResponse::from(tokens)),
    ))
}

#[derive(Deserialize)]
struct AuthenticatedTotpBeginRequest {
    display_name: String,
}

#[derive(Serialize)]
struct AuthenticatedTotpBeginResponse {
    credential_id: Uuid,
    otpauth_uri: String,
    expires_at_unix: i64,
}

impl Drop for AuthenticatedTotpBeginResponse {
    fn drop(&mut self) {
        self.otpauth_uri.zeroize();
    }
}

async fn begin_authenticated_totp_enrollment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AuthenticatedTotpBeginRequest>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<AuthenticatedTotpBeginResponse>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    if request.display_name.chars().count() > 80
        || request.display_name.chars().any(char::is_control)
    {
        return Err(ApiError::invalid_registration());
    }
    if !state
        .endpoint_limiter
        .allow(&format!("totp-enroll-begin:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let key_ring = state
        .mfa_totp_keyring
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;
    let account_label = sqlx::query_scalar::<_, String>(
        "SELECT email_normalized FROM accounts WHERE id = $1 AND status = 'active'",
    )
    .bind(identity.account_id)
    .fetch_optional(&state.database)
    .await
    .map_err(|_| ApiError::internal())?
    .ok_or_else(ApiError::unauthorized)?;
    let enrollment = crate::mfa::enrollment::begin_totp_enrollment(
        &state.database,
        Some(key_ring),
        identity.account_id,
        identity.mfa_authenticated_at_unix,
        &request.display_name,
        &account_label,
    )
    .await
    .map_err(map_totp_enrollment_error)?;

    Ok(no_store_json(AuthenticatedTotpBeginResponse {
        credential_id: enrollment.credential_id,
        otpauth_uri: enrollment.otpauth_uri().to_owned(),
        expires_at_unix: enrollment.expires_at_unix,
    }))
}

#[derive(Deserialize)]
struct AuthenticatedTotpConfirmRequest {
    credential_id: Uuid,
    code: String,
}

async fn confirm_authenticated_totp_enrollment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AuthenticatedTotpConfirmRequest>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if request.code.len() > 8 {
        return Err(ApiError::invalid_credentials());
    }
    if !crate::mfa::has_recent_mfa_reauthentication(identity.mfa_authenticated_at_unix) {
        return Err(ApiError::recent_mfa_required());
    }
    if !state
        .endpoint_limiter
        .allow(&format!("totp-enroll-confirm:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let key_ring = state
        .mfa_totp_keyring
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;
    let code = Zeroizing::new(request.code);
    let confirmed = crate::mfa::enrollment::confirm_totp_enrollment(
        &state.database,
        key_ring,
        identity.account_id,
        request.credential_id,
        code.as_str(),
    )
    .await
    .map_err(map_totp_enrollment_error)?;
    if !confirmed {
        return Err(ApiError::invalid_credentials());
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct PasskeyEnrollmentBeginRequest {
    display_name: String,
}

#[derive(Serialize)]
struct PasskeyEnrollmentBeginResponse {
    challenge_id: Uuid,
    options: webauthn_rs::prelude::CreationChallengeResponse,
    expires_at_unix: i64,
}

async fn begin_passkey_enrollment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<PasskeyEnrollmentBeginRequest>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<PasskeyEnrollmentBeginResponse>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("passkey-enroll-begin:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let webauthn = state
        .webauthn
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;
    let result = crate::mfa::webauthn::begin_enrollment(
        &state.database,
        webauthn,
        identity.account_id,
        identity.session_id,
        identity.mfa_authenticated_at_unix,
        &request.display_name,
    )
    .await
    .map_err(map_passkey_error)?;
    Ok(no_store_json(PasskeyEnrollmentBeginResponse {
        challenge_id: result.challenge_id,
        options: result.options,
        expires_at_unix: result.expires_at_unix,
    }))
}

async fn finish_passkey_enrollment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<crate::mfa::webauthn::PasskeyEnrollmentFinish>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<serde_json::Value>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("passkey-enroll-finish:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let webauthn = state
        .webauthn
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;
    let factor_id = crate::mfa::webauthn::finish_enrollment(
        &state.database,
        webauthn,
        identity.account_id,
        identity.session_id,
        identity.mfa_authenticated_at_unix,
        request,
    )
    .await
    .map_err(map_passkey_error)?;
    Ok(no_store_json(
        serde_json::json!({ "credential_id": factor_id }),
    ))
}

async fn passkey_factors(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<Vec<crate::mfa::webauthn::PasskeyFactor>>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    let factors = crate::mfa::webauthn::list_factors(&state.database, identity.account_id)
        .await
        .map_err(map_passkey_error)?;
    Ok(no_store_json(factors))
}

async fn revoke_passkey_factor(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(credential_id): Path<Uuid>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        StatusCode,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("passkey-revoke:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let revoked = crate::mfa::webauthn::revoke_factor(
        &state.database,
        identity.account_id,
        credential_id,
        identity.mfa_authenticated_at_unix,
    )
    .await
    .map_err(map_passkey_error)?;
    if !revoked {
        return Err(ApiError::not_found());
    }
    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        StatusCode::NO_CONTENT,
    ))
}

#[derive(Deserialize)]
struct PasskeyLoginBeginRequest {
    challenge_id: Uuid,
    pre_auth_session_id: Uuid,
    pre_auth_token: String,
}

impl Drop for PasskeyLoginBeginRequest {
    fn drop(&mut self) {
        self.pre_auth_token.zeroize();
    }
}

async fn begin_passkey_login(
    State(state): State<AppState>,
    Json(mut request): Json<PasskeyLoginBeginRequest>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<crate::mfa::webauthn::PasskeyLoginStart>,
    ),
    ApiError,
> {
    if request.pre_auth_token.len() > 64 {
        return Err(ApiError::invalid_credentials());
    }
    if !state
        .endpoint_limiter
        .allow(&request.challenge_id.to_string())
    {
        return Err(ApiError::rate_limited());
    }
    let webauthn = state
        .webauthn
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;
    let pre_auth_token = Zeroizing::new(std::mem::take(&mut request.pre_auth_token));
    let result = crate::mfa::webauthn::begin_login(
        &state.database,
        webauthn,
        request.challenge_id,
        request.pre_auth_session_id,
        pre_auth_token.as_str(),
    )
    .await
    .map_err(map_passkey_error)?
    .ok_or_else(ApiError::invalid_credentials)?;
    Ok(no_store_json(result))
}

async fn finish_passkey_login(
    State(state): State<AppState>,
    Json(request): Json<crate::mfa::webauthn::PasskeyLoginFinish>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<TokenResponse>,
    ),
    ApiError,
> {
    if request.pre_auth_token.len() > 64 {
        return Err(ApiError::invalid_credentials());
    }
    if !state
        .endpoint_limiter
        .allow(&request.challenge_id.to_string())
    {
        return Err(ApiError::rate_limited());
    }
    let webauthn = state
        .webauthn
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;
    let tokens = crate::mfa::webauthn::finish_login(&state.database, webauthn, request)
        .await
        .map_err(map_passkey_error)?
        .ok_or_else(ApiError::invalid_credentials)?;
    Ok(no_store_json(TokenResponse::from(tokens)))
}

async fn revoke_mfa_factor(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(credential_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if !state
        .endpoint_limiter
        .allow(&format!("mfa-revoke:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }
    let revoked = crate::mfa::revocation::revoke_totp_factor(
        &state.database,
        identity.account_id,
        credential_id,
        identity.mfa_authenticated_at_unix,
    )
    .await
    .map_err(map_totp_revocation_error)?;
    if !revoked {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct MfaFactorResponse {
    id: Uuid,
    display_name: String,
}

async fn mfa_factors(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<Vec<MfaFactorResponse>>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    let factors = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT id, display_name FROM mfa_credentials \
         WHERE account_id = $1 AND kind = 'totp' AND status = 'active' \
         ORDER BY created_at, id",
    )
    .bind(identity.account_id)
    .fetch_all(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;

    Ok(no_store_json(
        factors
            .into_iter()
            .map(|(id, display_name)| MfaFactorResponse { id, display_name })
            .collect(),
    ))
}

#[derive(Deserialize)]
struct TotpReauthenticationRequest {
    factor_id: Uuid,
    code: String,
}

#[derive(Serialize)]
struct TotpReauthenticationResponse {
    mfa_authenticated_at_unix: i64,
}

async fn reauthenticate_totp(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<TotpReauthenticationRequest>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<TotpReauthenticationResponse>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    if request.code.len() > 8 {
        return Err(ApiError::invalid_credentials());
    }
    if !state
        .endpoint_limiter
        .allow(&format!("mfa-reauthenticate:{}", identity.account_id))
    {
        return Err(ApiError::rate_limited());
    }

    let key_ring = state
        .mfa_totp_keyring
        .as_deref()
        .ok_or_else(ApiError::mfa_unavailable)?;
    let code = Zeroizing::new(request.code);
    let authenticated_at = reauthenticate_session_with_totp(
        &state.database,
        key_ring,
        identity.account_id,
        identity.session_id,
        request.factor_id,
        code.as_str(),
    )
    .await
    .map_err(map_session_error)?
    .ok_or_else(ApiError::invalid_credentials)?;

    Ok(no_store_json(TotpReauthenticationResponse {
        mfa_authenticated_at_unix: authenticated_at,
    }))
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    revoke_current_session(&state.database, identity.account_id, identity.session_id)
        .await
        .map_err(map_session_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct SessionResponse {
    session_id: Uuid,
    device_name: Option<String>,
    created_at_unix: i64,
    last_seen_at_unix: i64,
    refresh_expires_at_unix: i64,
    is_current: bool,
}

impl From<SessionSummary> for SessionResponse {
    fn from(value: SessionSummary) -> Self {
        Self {
            session_id: value.session_id,
            device_name: value.device_name,
            created_at_unix: value.created_at_unix,
            last_seen_at_unix: value.last_seen_at_unix,
            refresh_expires_at_unix: value.refresh_expires_at_unix,
            is_current: value.is_current,
        }
    }
}

async fn sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<Vec<SessionResponse>>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    let sessions = list_active_sessions(&state.database, identity.account_id, identity.session_id)
        .await
        .map_err(map_session_error)?;
    Ok(no_store_json(
        sessions.into_iter().map(Into::into).collect(),
    ))
}

#[derive(Deserialize)]
struct SecurityEventsQuery {
    limit: Option<u16>,
    before_unix: Option<i64>,
    before_id: Option<Uuid>,
}

#[derive(Serialize)]
struct SecurityEventResponse {
    id: Uuid,
    event_type: String,
    occurred_at_unix: i64,
    session_id: Option<Uuid>,
    metadata: serde_json::Value,
}

/// Return a bounded, account-scoped timeline of authentication and account security events.
async fn security_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SecurityEventsQuery>,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<Vec<SecurityEventResponse>>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    if query.before_unix.is_some() != query.before_id.is_some() {
        return Err(ApiError::bad_request());
    }
    let limit = query.limit.unwrap_or(50).clamp(1, 100) as i64;
    let rows = sqlx::query(
        "SELECT id, event_type, FLOOR(EXTRACT(EPOCH FROM occurred_at))::BIGINT AS occurred_at_unix, \\
                NULL::UUID AS session_id, metadata \\
         FROM security_events \\
         WHERE account_id = $1 AND ($2::BIGINT IS NULL OR (FLOOR(EXTRACT(EPOCH FROM occurred_at))::BIGINT, id) < ($2, $3)) \\
         UNION ALL \\
         SELECT id, event_type, FLOOR(EXTRACT(EPOCH FROM occurred_at))::BIGINT AS occurred_at_unix, \\
                session_id, metadata \\
         FROM account_session_security_events \\
         WHERE account_id = $1 AND ($2::BIGINT IS NULL OR (FLOOR(EXTRACT(EPOCH FROM occurred_at))::BIGINT, id) < ($2, $3)) \\
         ORDER BY occurred_at_unix DESC, id DESC LIMIT $4",
    )
    .bind(identity.account_id)
    .bind(query.before_unix)
    .bind(query.before_id)
    .bind(limit)
    .fetch_all(&state.database)
    .await
    .map_err(|_| ApiError::internal())?;

    use sqlx::Row;
    let events = rows
        .into_iter()
        .map(|row| {
            Ok(SecurityEventResponse {
                id: row.try_get("id").map_err(|_| ApiError::internal())?,
                event_type: row
                    .try_get("event_type")
                    .map_err(|_| ApiError::internal())?,
                occurred_at_unix: row
                    .try_get("occurred_at_unix")
                    .map_err(|_| ApiError::internal())?,
                session_id: row
                    .try_get("session_id")
                    .map_err(|_| ApiError::internal())?,
                metadata: row.try_get("metadata").map_err(|_| ApiError::internal())?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    Ok(no_store_json(events))
}

async fn revoke_one_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    let revoked = revoke_session(
        &state.database,
        identity.account_id,
        identity.session_id,
        session_id,
    )
    .await
    .map_err(map_session_error)?;
    if !revoked {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn revoke_others(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<
    (
        [(axum::http::header::HeaderName, &'static str); 1],
        Json<RevokedSessionsResponse>,
    ),
    ApiError,
> {
    let identity = authenticated_identity(&state, &headers).await?;
    let revoked_count =
        revoke_other_sessions(&state.database, identity.account_id, identity.session_id)
            .await
            .map_err(map_session_error)?;
    Ok(no_store_json(RevokedSessionsResponse { revoked_count }))
}

#[derive(Serialize)]
struct RevokedSessionsResponse {
    revoked_count: u64,
}

/// Private account metadata must never be stored by browsers or intermediaries.
fn no_store_json<T>(body: T) -> ([(axum::http::header::HeaderName, &'static str); 1], Json<T>) {
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(body),
    )
}

async fn authenticated_identity(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<SessionIdentity, ApiError> {
    let token = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| !value.is_empty() && value.len() <= 64)
        .ok_or_else(ApiError::unauthorized)?;

    authenticate_access_token(&state.database, token)
        .await
        .map_err(map_session_error)?
        .ok_or_else(ApiError::unauthorized)
}

#[derive(Serialize)]
struct ErrorEnvelope {
    error: ErrorDetail,
}

#[derive(Serialize)]
struct ErrorDetail {
    code: &'static str,
    message_key: &'static str,
    request_id: Uuid,
}

struct ApiError {
    status: StatusCode,
    code: &'static str,
    message_key: &'static str,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message_key: &'static str) -> Self {
        Self {
            status,
            code,
            message_key,
        }
    }

    fn registration_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "ACCOUNT_REGISTRATION_UNAVAILABLE",
            "account.registration_unavailable",
        )
    }

    fn invalid_registration() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "ACCOUNT_REGISTRATION_INVALID",
            "account.registration_invalid",
        )
    }

    fn conflict() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "ACCOUNT_ENROLLMENT_CONFLICT",
            "account.enrollment_conflict",
        )
    }

    fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "common.internal_error",
        )
    }

    fn invalid_password() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "ACCOUNT_PASSWORD_INVALID",
            "account.password_invalid",
        )
    }

    fn password_reused() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "ACCOUNT_PASSWORD_REUSED",
            "account.password_reused",
        )
    }

    fn recent_mfa_required() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "AUTH_RECENT_MFA_REQUIRED",
            "auth.recent_mfa_required",
        )
    }

    fn invalid_credentials() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "AUTH_INVALID_CREDENTIALS",
            "auth.invalid_credentials",
        )
    }

    fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "AUTH_UNAUTHORIZED",
            "auth.unauthorized",
        )
    }

    fn login_rate_limit_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "AUTH_RATE_LIMIT_UNAVAILABLE",
            "auth.rate_limit_unavailable",
        )
    }

    fn rate_limited() -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "AUTH_RATE_LIMITED",
            "auth.rate_limited",
        )
    }

    fn mfa_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "AUTH_MFA_UNAVAILABLE",
            "auth.mfa_unavailable",
        )
    }

    fn not_found() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "RESOURCE_NOT_FOUND",
            "common.not_found",
        )
    }

    fn forbidden() -> Self {
        Self::new(StatusCode::FORBIDDEN, "AUTH_FORBIDDEN", "auth.forbidden")
    }
}

fn map_family_error(error: crate::family::FamilyError) -> ApiError {
    use crate::family::FamilyError;
    match error {
        FamilyError::NotAuthorized => ApiError::forbidden(),
        FamilyError::NotFound => ApiError::not_found(),
        FamilyError::Conflict => ApiError::conflict(),
        FamilyError::Database(_) => ApiError::internal(),
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(ErrorEnvelope {
            error: ErrorDetail {
                code: self.code,
                message_key: self.message_key,
                request_id: Uuid::new_v4(),
            },
        });
        (self.status, body).into_response()
    }
}

fn map_passkey_error(error: crate::mfa::webauthn::PasskeyError) -> ApiError {
    use crate::mfa::webauthn::PasskeyError;
    match error {
        PasskeyError::RecentMfaRequired => ApiError::recent_mfa_required(),
        PasskeyError::Unavailable => ApiError::unauthorized(),
        PasskeyError::InvalidCeremony | PasskeyError::InvalidPasskey => {
            ApiError::invalid_credentials()
        }
        PasskeyError::DuplicateCredential | PasskeyError::LastActiveFactorRequired => {
            ApiError::conflict()
        }
        PasskeyError::TooManyPendingCeremonies => ApiError::rate_limited(),
        PasskeyError::RandomFailure
        | PasskeyError::Serialization
        | PasskeyError::Database(_)
        | PasskeyError::Session(_)
        | PasskeyError::Recovery(_) => ApiError::internal(),
    }
}

fn map_totp_enrollment_error(error: crate::mfa::enrollment::EnrollmentError) -> ApiError {
    use crate::mfa::enrollment::EnrollmentError;
    match error {
        EnrollmentError::RecentAuthenticationRequired => ApiError::recent_mfa_required(),
        EnrollmentError::KeyRingUnavailable => ApiError::mfa_unavailable(),
        EnrollmentError::InvalidDisplayName => ApiError::invalid_registration(),
        EnrollmentError::AccountUnavailable => ApiError::unauthorized(),
        EnrollmentError::Database(_)
        | EnrollmentError::InvalidSystemClock
        | EnrollmentError::InvalidStoredConfiguration
        | EnrollmentError::Secret(_)
        | EnrollmentError::Provisioning(_)
        | EnrollmentError::Verification(_)
        | EnrollmentError::Persistence(_) => ApiError::internal(),
    }
}

fn map_totp_revocation_error(error: crate::mfa::revocation::TotpRevocationError) -> ApiError {
    use crate::mfa::revocation::TotpRevocationError;
    match error {
        TotpRevocationError::RecentAuthenticationRequired => ApiError::recent_mfa_required(),
        TotpRevocationError::LastActiveFactorRequired => ApiError::conflict(),
        TotpRevocationError::Database(_) => ApiError::internal(),
    }
}

fn map_email_change_error(error: crate::auth::email_change::EmailChangeError) -> ApiError {
    use crate::auth::email_change::EmailChangeError;
    match error {
        EmailChangeError::InvalidEmail | EmailChangeError::InvalidDisplayName => {
            ApiError::invalid_registration()
        }
        EmailChangeError::RecentMfaAuthenticationRequired => ApiError::recent_mfa_required(),
        EmailChangeError::SessionUnavailable => ApiError::unauthorized(),
        EmailChangeError::Database(_)
        | EmailChangeError::RandomFailure
        | EmailChangeError::MailOutbox(_) => ApiError::internal(),
    }
}

fn map_password_reset_error(error: crate::auth::password_reset::PasswordResetError) -> ApiError {
    use crate::auth::password_reset::PasswordResetError;
    match error {
        PasswordResetError::InvalidEmail => ApiError::invalid_registration(),
        PasswordResetError::InvalidPassword => ApiError::invalid_password(),
        PasswordResetError::PasswordReuse => ApiError::password_reused(),
        PasswordResetError::Database(_)
        | PasswordResetError::Password(_)
        | PasswordResetError::RandomFailure
        | PasswordResetError::MailOutbox(_) => ApiError::internal(),
    }
}

fn map_registration_error(error: crate::auth::registration::RegistrationError) -> ApiError {
    use crate::auth::registration::RegistrationError;
    match error {
        RegistrationError::InvalidEmail
        | RegistrationError::InvalidProfile
        | RegistrationError::Password(PasswordError::InvalidPassword) => {
            ApiError::invalid_registration()
        }
        RegistrationError::HandleTaken => ApiError::conflict(),
        RegistrationError::Database(_)
        | RegistrationError::Password(_)
        | RegistrationError::RandomFailure
        | RegistrationError::MissingProofKey
        | RegistrationError::MailOutbox(_) => ApiError::internal(),
    }
}

fn map_onboarding_error(error: crate::mfa::onboarding::OnboardingError) -> ApiError {
    use crate::mfa::onboarding::OnboardingError;
    match error {
        OnboardingError::InvalidProof => ApiError::invalid_credentials(),
        OnboardingError::KeyRingUnavailable => ApiError::mfa_unavailable(),
        OnboardingError::InvalidDisplayName => ApiError::invalid_registration(),
        OnboardingError::EnrollmentAlreadyPending => ApiError::conflict(),
        OnboardingError::InvalidSystemClock
        | OnboardingError::InvalidStoredConfiguration
        | OnboardingError::Database(_)
        | OnboardingError::RandomFailure
        | OnboardingError::Secret(_)
        | OnboardingError::Provisioning(_)
        | OnboardingError::Verification(_) => ApiError::internal(),
    }
}

fn map_password_change_error(error: PasswordError) -> ApiError {
    match error {
        PasswordError::InvalidPassword => ApiError::invalid_password(),
        PasswordError::PasswordReuse => ApiError::password_reused(),
        PasswordError::CurrentPasswordInvalid | PasswordError::AccountUnavailable => {
            ApiError::invalid_credentials()
        }
        PasswordError::RecentMfaAuthenticationRequired => ApiError::recent_mfa_required(),
        PasswordError::Database(_)
        | PasswordError::HashFailure
        | PasswordError::RandomFailure
        | PasswordError::InvalidSystemClock
        | PasswordError::CredentialAlreadyExists => ApiError::internal(),
    }
}

fn map_password_error(error: PasswordError) -> ApiError {
    match error {
        PasswordError::Database(_)
        | PasswordError::HashFailure
        | PasswordError::RandomFailure
        | PasswordError::InvalidSystemClock => ApiError::internal(),
        _ => ApiError::invalid_credentials(),
    }
}

fn map_login_challenge_error(error: crate::auth::login_challenge::LoginChallengeError) -> ApiError {
    use crate::auth::login_challenge::LoginChallengeError;
    match error {
        LoginChallengeError::NoActiveTotpFactor
        | LoginChallengeError::RecentPasswordAuthenticationRequired => {
            ApiError::invalid_credentials()
        }
        LoginChallengeError::RateLimited => ApiError::rate_limited(),
        LoginChallengeError::RecoveryCode(error) => map_recovery_code_error(error),
        LoginChallengeError::Database(_) => ApiError::internal(),
        LoginChallengeError::Session(error) => map_session_error(error),
        LoginChallengeError::RandomFailure | LoginChallengeError::Totp(_) => ApiError::internal(),
    }
}

fn map_recovery_code_error(error: RecoveryCodeError) -> ApiError {
    match error {
        RecoveryCodeError::RecentAuthenticationRequired => ApiError::new(
            StatusCode::FORBIDDEN,
            "AUTH_RECENT_MFA_REQUIRED",
            "auth.recent_mfa_required",
        ),
        RecoveryCodeError::AccountUnavailable => ApiError::unauthorized(),
        RecoveryCodeError::ActiveFactorRequired => ApiError::invalid_credentials(),
        RecoveryCodeError::RandomFailure
        | RecoveryCodeError::HashFailure
        | RecoveryCodeError::Database(_) => ApiError::internal(),
    }
}

fn map_session_error(error: SessionError) -> ApiError {
    match error {
        SessionError::SessionUnavailable | SessionError::RefreshTokenReuseDetected => {
            ApiError::unauthorized()
        }
        SessionError::RecentMfaAuthenticationRequired => ApiError::new(
            StatusCode::FORBIDDEN,
            "AUTH_RECENT_MFA_REQUIRED",
            "auth.recent_mfa_required",
        ),
        SessionError::InvalidDeviceName => ApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION_INVALID_DEVICE_NAME",
            "validation.invalid_device_name",
        ),
        SessionError::AccountNotReady => ApiError::unauthorized(),
        SessionError::RandomFailure
        | SessionError::ReceiptSerialization
        | SessionError::ReceiptCrypto(_)
        | SessionError::Totp(_)
        | SessionError::Database(_) => ApiError::internal(),
    }
}

#[derive(Clone)]
struct LocalEndpointRateLimiter {
    buckets: Arc<Mutex<HashMap<String, VecDeque<Instant>>>>,
    window: Duration,
    subject_limit: usize,
}

impl Default for LocalEndpointRateLimiter {
    fn default() -> Self {
        Self::with_limits(ENDPOINT_RATE_LIMIT_SUBJECT, ENDPOINT_RATE_LIMIT_WINDOW)
    }
}

impl LocalEndpointRateLimiter {
    fn with_limits(subject_limit: usize, window: Duration) -> Self {
        Self {
            buckets: Arc::default(),
            window,
            subject_limit: subject_limit.max(1),
        }
    }

    /// Apply a per-subject process-local guard. IP-based limits belong at the
    /// trusted ingress: behind a reverse proxy, the TCP peer is the proxy and
    /// an application-level peer-IP bucket would throttle every user together.
    fn allow(&self, subject: &str) -> bool {
        let subject_key = endpoint_rate_limit_key("subject", subject);
        let now = Instant::now();
        let cutoff = now - self.window;
        let mut buckets = self
            .buckets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        if let Some(attempts) = buckets.get_mut(&subject_key) {
            while attempts.front().is_some_and(|attempt| *attempt <= cutoff) {
                attempts.pop_front();
            }
            if attempts.len() >= self.subject_limit {
                return false;
            }
        }

        if buckets.len() >= MAX_ENDPOINT_RATE_LIMIT_BUCKETS && !buckets.contains_key(&subject_key) {
            buckets.retain(|_, attempts| {
                while attempts.front().is_some_and(|attempt| *attempt <= cutoff) {
                    attempts.pop_front();
                }
                !attempts.is_empty()
            });
            if buckets.len() >= MAX_ENDPOINT_RATE_LIMIT_BUCKETS
                && !buckets.contains_key(&subject_key)
            {
                return false;
            }
        }

        buckets.entry(subject_key).or_default().push_back(now);
        true
    }
}

fn endpoint_rate_limit_key(kind: &str, value: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(b"amethys-account-login-rate-limit-v1\0");
    digest.update(kind.as_bytes());
    digest.update(b"\0");
    digest.update(value.as_bytes());
    BASE64URL_NOPAD.encode(&digest.finalize())
}

#[cfg(test)]
mod tests {
    use super::{LocalEndpointRateLimiter, apply_api_cache_policy, map_login_challenge_error};
    use axum::http::{HeaderMap, HeaderValue, StatusCode, header::CACHE_CONTROL};

    #[test]
    fn account_api_responses_are_never_cached_even_when_a_handler_sets_a_policy() {
        let mut headers = HeaderMap::new();
        headers.insert(
            CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=3600"),
        );

        apply_api_cache_policy("/api/v1/account/profile", &mut headers);

        assert_eq!(headers[CACHE_CONTROL], "no-store");
    }

    #[test]
    fn non_api_health_routes_keep_their_existing_cache_policy() {
        let mut headers = HeaderMap::new();
        headers.insert(
            CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=30"),
        );

        apply_api_cache_policy("/health/ready", &mut headers);

        assert_eq!(headers[CACHE_CONTROL], "public, max-age=30");
    }

    #[test]
    fn private_json_responses_are_marked_no_store() {
        let (headers, _body) = super::no_store_json(vec!["private"]);
        assert_eq!(headers[0].0, axum::http::header::CACHE_CONTROL);
        assert_eq!(headers[0].1, "no-store");
    }

    #[test]
    fn persistent_login_challenge_limit_maps_to_http_429() {
        let error = map_login_challenge_error(
            crate::auth::login_challenge::LoginChallengeError::RateLimited,
        );
        assert_eq!(error.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(error.code, "AUTH_RATE_LIMITED");
    }

    #[test]
    fn endpoint_rate_limit_is_bounded_per_subject_without_cross_user_ip_throttling() {
        let limiter = LocalEndpointRateLimiter::default();
        for _ in 0..8 {
            assert!(limiter.allow("player@example.test"));
        }
        assert!(!limiter.allow("player@example.test"));
        assert!(limiter.allow("another@example.test"));
    }
}
