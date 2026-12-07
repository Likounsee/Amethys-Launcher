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
    extract::{ConnectInfo, DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use data_encoding::BASE64URL_NOPAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tracing::warn;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    auth::{
        login_challenge::{
            LoginTotpFactor, TotpLoginSubmission, begin_totp_login_challenge,
            list_login_totp_factors, verify_totp_login_challenge,
        },
        password::{PasswordError, verify_login_password},
        session::{
            SessionError, SessionIdentity, SessionSummary, SessionTokens,
            authenticate_access_token, list_active_sessions, reauthenticate_session_with_totp,
            revoke_current_session, revoke_other_sessions, revoke_session, rotate_refresh_token,
        },
    },
    mfa::secret::TotpKeyRing,
};

const LOGIN_WINDOW: Duration = Duration::from_secs(15 * 60);
const LOGIN_EMAIL_LIMIT: usize = 8;
const LOGIN_IP_LIMIT: usize = 60;
const MAX_RATE_LIMIT_BUCKETS: usize = 10_000;

#[derive(Clone)]
pub struct AppState {
    database: PgPool,
    mfa_totp_keyring: Option<Arc<TotpKeyRing>>,
    login_limiter: LoginRateLimiter,
}

impl AppState {
    pub fn new(database: PgPool, mfa_totp_keyring: Option<Arc<TotpKeyRing>>) -> Self {
        Self {
            database,
            mfa_totp_keyring,
            login_limiter: LoginRateLimiter::default(),
        }
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health/live", get(liveness))
        .route("/health/ready", get(readiness))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/mfa/totp/verify", post(verify_totp_login))
        .route(
            "/api/v1/auth/mfa/totp/reauthenticate",
            post(reauthenticate_totp),
        )
        .route("/api/v1/auth/mfa/factors", get(mfa_factors))
        .route("/api/v1/auth/refresh", post(refresh))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/sessions", get(sessions))
        .route("/api/v1/sessions/{session_id}", delete(revoke_one_session))
        .route("/api/v1/sessions/revoke-others", post(revoke_others))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(state)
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
        Err(error) => {
            warn!(error = %error, "database readiness check failed");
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
struct LoginChallengeResponse {
    challenge_id: Uuid,
    pre_auth_session_id: Uuid,
    pre_auth_token: String,
    expires_at_unix: i64,
    factors: Vec<LoginFactorResponse>,
}

async fn login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(request): Json<LoginRequest>,
) -> Result<Json<LoginChallengeResponse>, ApiError> {
    if request.email.len() > 254
        || request.password.is_empty()
        || request.password.len() > 1024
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

    if !state.login_limiter.allow(&email, &peer.ip().to_string()) {
        return Err(ApiError::rate_limited());
    }

    let password = Zeroizing::new(request.password);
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

    if factors.is_empty() {
        return Err(ApiError::invalid_credentials());
    }

    Ok(Json(LoginChallengeResponse {
        challenge_id: challenge.challenge_id,
        pre_auth_session_id: challenge.pre_auth_session_id,
        pre_auth_token: challenge.pre_auth_token.to_string(),
        expires_at_unix: challenge.expires_at_unix,
        factors: factors.into_iter().map(Into::into).collect(),
    }))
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
) -> Result<Json<TokenResponse>, ApiError> {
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

    Ok(Json(TokenResponse::from(tokens)))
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
        }
    }
}

async fn refresh(
    State(state): State<AppState>,
    Json(request): Json<RefreshRequest>,
) -> Result<Json<TokenResponse>, ApiError> {
    if request.refresh_token.len() > 64 {
        return Err(ApiError::unauthorized());
    }
    let refresh_token = Zeroizing::new(request.refresh_token);
    let tokens = rotate_refresh_token(&state.database, refresh_token.as_str())
        .await
        .map_err(map_session_error)?;
    Ok(Json(TokenResponse::from(tokens)))
}

#[derive(Serialize)]
struct MfaFactorResponse {
    id: Uuid,
    display_name: String,
}

async fn mfa_factors(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<MfaFactorResponse>>, ApiError> {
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

    Ok(Json(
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
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<TotpReauthenticationRequest>,
) -> Result<Json<TotpReauthenticationResponse>, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    if request.code.len() > 8 {
        return Err(ApiError::invalid_credentials());
    }
    if !state
        .login_limiter
        .allow(&identity.account_id.to_string(), &peer.ip().to_string())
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

    Ok(Json(TotpReauthenticationResponse {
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
) -> Result<Json<Vec<SessionResponse>>, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    let sessions = list_active_sessions(&state.database, identity.account_id, identity.session_id)
        .await
        .map_err(map_session_error)?;
    Ok(Json(sessions.into_iter().map(Into::into).collect()))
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
) -> Result<Json<RevokedSessionsResponse>, ApiError> {
    let identity = authenticated_identity(&state, &headers).await?;
    let revoked_count =
        revoke_other_sessions(&state.database, identity.account_id, identity.session_id)
            .await
            .map_err(map_session_error)?;
    Ok(Json(RevokedSessionsResponse { revoked_count }))
}

#[derive(Serialize)]
struct RevokedSessionsResponse {
    revoked_count: u64,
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

    fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "common.internal_error",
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
        LoginChallengeError::Database(_) => ApiError::internal(),
        LoginChallengeError::RandomFailure
        | LoginChallengeError::Totp(_)
        | LoginChallengeError::Session(_) => ApiError::internal(),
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
        SessionError::RandomFailure | SessionError::Totp(_) | SessionError::Database(_) => {
            ApiError::internal()
        }
    }
}

#[derive(Clone, Default)]
struct LoginRateLimiter {
    buckets: Arc<Mutex<HashMap<String, VecDeque<Instant>>>>,
}

impl LoginRateLimiter {
    fn allow(&self, email: &str, ip: &str) -> bool {
        let email_key = rate_limit_key("email", email);
        let ip_key = rate_limit_key("ip", ip);
        let now = Instant::now();
        let cutoff = now - LOGIN_WINDOW;
        let mut buckets = self
            .buckets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        for key in [&email_key, &ip_key] {
            if let Some(attempts) = buckets.get_mut(key) {
                while attempts.front().is_some_and(|attempt| *attempt <= cutoff) {
                    attempts.pop_front();
                }
            }
        }

        let email_blocked = buckets
            .get(&email_key)
            .is_some_and(|attempts| attempts.len() >= LOGIN_EMAIL_LIMIT);
        let ip_blocked = buckets
            .get(&ip_key)
            .is_some_and(|attempts| attempts.len() >= LOGIN_IP_LIMIT);
        if email_blocked || ip_blocked {
            return false;
        }

        if buckets.len() >= MAX_RATE_LIMIT_BUCKETS
            && (!buckets.contains_key(&email_key) || !buckets.contains_key(&ip_key))
        {
            buckets.retain(|_, attempts| {
                while attempts.front().is_some_and(|attempt| *attempt <= cutoff) {
                    attempts.pop_front();
                }
                !attempts.is_empty()
            });
            if buckets.len() >= MAX_RATE_LIMIT_BUCKETS
                && (!buckets.contains_key(&email_key) || !buckets.contains_key(&ip_key))
            {
                return false;
            }
        }

        buckets.entry(email_key).or_default().push_back(now);
        buckets.entry(ip_key).or_default().push_back(now);
        true
    }
}

fn rate_limit_key(kind: &str, value: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(b"amethys-account-login-rate-limit-v1\0");
    digest.update(kind.as_bytes());
    digest.update(b"\0");
    digest.update(value.as_bytes());
    BASE64URL_NOPAD.encode(&digest.finalize())
}

#[cfg(test)]
mod tests {
    use super::LoginRateLimiter;

    #[test]
    fn login_rate_limit_is_bounded_per_email_and_ip() {
        let limiter = LoginRateLimiter::default();
        for _ in 0..8 {
            assert!(limiter.allow("player@example.test", "192.0.2.1"));
        }
        assert!(!limiter.allow("player@example.test", "192.0.2.1"));
        assert!(limiter.allow("another@example.test", "192.0.2.1"));
    }
}
