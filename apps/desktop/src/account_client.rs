//! Typed HTTP client for the Amethys Account API.
//!
//! Authentication material is never written to launcher preferences or logs.
//! The desktop persists the rotating refresh token and its stable retry ID in the OS credential vault;
//! passwords, access tokens, MFA proofs and onboarding secrets remain transient.
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{io::Read, time::Duration};

#[cfg(not(target_os = "windows"))]
use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    process::Command,
    thread,
    time::Instant,
};
use url::{Host, Url};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

/// Public production account API, verified through the Cloudflare Tunnel deployment.
/// Developers and test environments can override it with AMETHYS_ACCOUNT_API_URL.
const DEFAULT_ACCOUNT_API_URL: &str = "https://api.likounsee.com";
const API_PREFIX: &str = "api/v1/";
const MAX_REQUEST_BYTES: usize = 16 * 1024;
const MAX_RESPONSE_BYTES: u64 = 64 * 1024;
const MAX_EXPORT_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountApiError {
    pub status: Option<u16>,
    pub code: Option<String>,
    pub message_key: Option<String>,
    pub message: String,
}

impl std::fmt::Display for AccountApiError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for AccountApiError {}

#[derive(Debug, Deserialize)]
pub struct Accepted {
    pub status: String,
    pub message_key: String,
}

#[derive(Debug, Deserialize)]
pub struct HandleAvailability {
    pub available: bool,
    pub suggestions: Vec<String>,
}

#[derive(Deserialize)]
pub struct OnboardingToken {
    pub onboarding_token: String,
    pub expires_at_unix: i64,
}
impl Drop for OnboardingToken {
    fn drop(&mut self) {
        self.onboarding_token.zeroize();
    }
}

#[derive(Deserialize)]
pub struct TotpEnrollment {
    pub credential_id: String,
    pub otpauth_uri: String,
    pub expires_at_unix: i64,
}
impl Drop for TotpEnrollment {
    fn drop(&mut self) {
        self.otpauth_uri.zeroize();
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct LoginFactor {
    pub id: String,
    pub display_name: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RecoveryLoginChallenge {
    pub challenge_id: String,
    pub pre_auth_session_id: String,
}

#[derive(Clone, Deserialize)]
pub struct LoginChallenge {
    pub challenge_id: String,
    pub pre_auth_session_id: String,
    pub pre_auth_token: String,
    pub expires_at_unix: i64,
    pub factors: Vec<LoginFactor>,
    pub recovery_challenge: Option<RecoveryLoginChallenge>,
    #[serde(default)]
    pub passkey_available: bool,
}
impl Drop for LoginChallenge {
    fn drop(&mut self) {
        self.pre_auth_token.zeroize();
    }
}

#[derive(Deserialize)]
pub struct RecoveryCodes {
    pub codes: Vec<String>,
}
impl Drop for RecoveryCodes {
    fn drop(&mut self) {
        for code in &mut self.codes {
            code.zeroize();
        }
    }
}

#[derive(Deserialize)]
pub struct SessionTokens {
    pub session_id: String,
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub access_expires_at_unix: i64,
    pub refresh_expires_at_unix: i64,
    /// Server-issued request identity to use for the next refresh rotation.
    pub refresh_request_id: Uuid,
}

impl Drop for SessionTokens {
    fn drop(&mut self) {
        self.access_token.zeroize();
        self.refresh_token.zeroize();
    }
}

#[derive(Debug, Deserialize)]
pub struct MfaFactor {
    pub id: String,
    pub display_name: String,
}

#[derive(Debug, Deserialize)]
pub struct PasskeyCeremony {
    pub challenge_id: String,
    pub options: serde_json::Value,
    pub expires_at_unix: i64,
}

#[derive(Debug, Deserialize)]
pub struct PasskeyFactor {
    pub id: String,
    pub display_name: String,
    pub created_at_unix: i64,
}

/// Name of this computer as the user knows it (the "PC name" of the system
/// settings), sent as the device / passkey label so sessions are recognisable.
/// Nothing else about the hardware is collected.
#[must_use]
pub fn device_label() -> String {
    let raw = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .unwrap_or_default();
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|character| !character.is_control())
        .take(60)
        .collect();
    if cleaned.is_empty() {
        "Amethys Desktop".to_owned()
    } else {
        cleaned
    }
}

#[derive(Debug, Deserialize)]
struct PasskeyEnrollmentResult {
    credential_id: String,
}

#[derive(Debug, Deserialize)]
pub struct AccountProfile {
    pub email: String,
    pub display_name: Option<String>,
    pub created_at_unix: i64,
}

#[derive(Debug, Deserialize)]
pub struct SocialProfile {
    pub handle: String,
    pub display_name: Option<String>,
    pub bio: String,
    pub avatar_asset_key: Option<String>,
    pub banner_asset_key: Option<String>,
    pub profile_visibility: String,
    pub activity_visibility: String,
    pub show_presence: bool,
    pub show_game_activity: bool,
    pub created_at_unix: i64,
    pub updated_at_unix: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileAssetKind {
    Avatar,
    Banner,
}

impl ProfileAssetKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Avatar => "avatar",
            Self::Banner => "banner",
        }
    }

    fn max_bytes(self) -> usize {
        match self {
            Self::Avatar => 8 * 1024 * 1024,
            Self::Banner => 16 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ProfileAssetUploadResponse {
    asset_key: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GameAchievementEntry {
    pub source: String,
    pub external_game_id: String,
    pub achievement_id: String,
    pub title: String,
    pub description: Option<String>,
    pub icon_asset_key: Option<String>,
    pub progress_current: Option<i64>,
    pub progress_target: Option<i64>,
    pub unlocked_at_unix: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProfileGaming {
    pub game_activity: Vec<GameActivityEntry>,
    pub achievements: Vec<GameAchievementEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GameActivityEntry {
    pub external_game_id: String,
    pub game_title: String,
    pub total_play_seconds: i64,
    pub first_played_at_unix: Option<i64>,
    pub last_played_at_unix: Option<i64>,
    pub updated_at_unix: i64,
}

#[derive(Serialize)]
struct RecordGameSessionRequest<'a> {
    session_id: Uuid,
    external_game_id: &'a str,
    game_title: &'a str,
    started_at_unix: i64,
    ended_at_unix: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FamilyMember {
    pub family_id: Uuid,
    pub account_id: Uuid,
    pub handle: Option<String>,
    pub role: String,
    pub status: String,
    pub maximum_age_category: Option<i16>,
    pub allow_profile_discovery: Option<bool>,
    pub allow_friend_requests: Option<bool>,
    pub allow_chat: Option<bool>,
    pub allow_external_connections: Option<bool>,
    pub allow_mature_content: Option<bool>,
    pub require_purchase_approval: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct FamilyChildPolicy {
    pub maximum_age_category: i16,
    pub allow_profile_discovery: bool,
    pub allow_friend_requests: bool,
    pub allow_chat: bool,
    pub allow_external_connections: bool,
    pub allow_mature_content: bool,
    pub require_purchase_approval: bool,
}

#[derive(Debug, Deserialize)]
struct CreateFamilyResponse {
    family_id: Uuid,
}

#[derive(Serialize)]
struct InviteFamilyChildRequest<'a> {
    handle: &'a str,
}

#[derive(Debug, Deserialize)]
pub struct FriendSummary {
    pub handle: String,
    pub display_name: Option<String>,
    pub since_unix: i64,
}

#[derive(Debug, Deserialize)]
pub struct FriendRequestSummary {
    pub handle: String,
    pub display_name: Option<String>,
    pub requested_at_unix: i64,
    pub requested_by_me: bool,
}

#[derive(Serialize)]
pub struct SocialProfileUpdate<'a> {
    pub handle: &'a str,
    pub bio: &'a str,
    pub profile_visibility: &'a str,
    pub activity_visibility: &'a str,
    pub show_presence: bool,
    pub show_game_activity: bool,
    pub preferred_locale: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
pub struct EmailChangeAccepted {
    pub status: String,
    pub message_key: String,
}

#[derive(Debug, Deserialize)]
pub struct SessionSummary {
    pub session_id: String,
    pub device_name: Option<String>,
    pub created_at_unix: i64,
    pub last_seen_at_unix: i64,
    pub refresh_expires_at_unix: i64,
    pub is_current: bool,
}

#[derive(Debug, Deserialize)]
pub struct RevokedSessions {
    pub revoked_count: u64,
}

#[derive(Debug, Deserialize)]
struct ReauthenticationResponse {
    mfa_authenticated_at_unix: i64,
}

#[derive(Serialize)]
struct Credentials<'a> {
    email: &'a str,
    password: &'a str,
}

#[derive(Serialize)]
struct Registration<'a> {
    email: &'a str,
    password: &'a str,
    display_name: &'a str,
    handle: &'a str,
}

#[derive(Serialize)]
struct RegistrationWithPersonalProfile<'a> {
    email: &'a str,
    password: &'a str,
    display_name: &'a str,
    handle: &'a str,
    first_name: &'a str,
    last_name: &'a str,
    age_band: &'a str,
}

#[derive(Serialize)]
struct HandleCheck<'a> {
    handle: &'a str,
}

#[derive(Serialize)]
struct Email<'a> {
    email: &'a str,
}

#[derive(Serialize)]
struct EmailVerificationCode<'a> {
    email: &'a str,
    code: &'a str,
}

#[derive(Serialize)]
struct EmailChangeRequest<'a> {
    new_email: &'a str,
}

#[derive(Serialize)]
struct EmailChangeConfirm<'a> {
    token: &'a str,
}

#[derive(Serialize)]
struct UpdateProfileRequest<'a> {
    display_name: &'a str,
}

#[derive(Serialize)]
struct PasswordResetConfirm<'a> {
    token: &'a str,
    new_password: &'a str,
}

#[derive(Serialize)]
struct BootstrapCredentials<'a> {
    email: &'a str,
    password: &'a str,
}

#[derive(Serialize)]
struct InitialTotpBegin<'a> {
    onboarding_token: &'a str,
    display_name: &'a str,
    account_label: &'a str,
}

#[derive(Serialize)]
struct InitialTotpConfirm<'a> {
    onboarding_token: &'a str,
    credential_id: &'a str,
    code: &'a str,
}

#[derive(Serialize)]
struct LoginRequest<'a> {
    email: &'a str,
    password: &'a str,
    device_name: Option<&'a str>,
}

#[derive(Serialize)]
struct LoginTotpRequest<'a> {
    challenge_id: &'a str,
    pre_auth_session_id: &'a str,
    pre_auth_token: &'a str,
    factor_id: &'a str,
    code: &'a str,
    device_name: Option<&'a str>,
}

#[derive(Serialize)]
struct RecoveryLoginRequest<'a> {
    challenge_id: &'a str,
    pre_auth_session_id: &'a str,
    pre_auth_token: &'a str,
    code: &'a str,
    device_name: Option<&'a str>,
}

#[derive(Serialize)]
struct PasskeyLoginBeginRequest<'a> {
    challenge_id: &'a str,
    pre_auth_session_id: &'a str,
    pre_auth_token: &'a str,
}

#[derive(Serialize)]
struct PasskeyLoginFinishRequest<'a> {
    challenge_id: &'a str,
    pre_auth_session_id: &'a str,
    pre_auth_token: &'a str,
    credential: &'a serde_json::Value,
    device_name: Option<&'a str>,
}

#[derive(Serialize)]
struct PasskeyEnrollmentBeginRequest<'a> {
    display_name: &'a str,
}

#[derive(Serialize)]
struct PasskeyEnrollmentFinishRequest<'a> {
    challenge_id: &'a str,
    credential: &'a serde_json::Value,
}

#[derive(Serialize)]
struct InitialPasskeyBeginRequest<'a> {
    onboarding_token: &'a str,
    display_name: &'a str,
}

#[derive(Serialize)]
struct InitialPasskeyFinishRequest<'a> {
    onboarding_token: &'a str,
    challenge_id: &'a str,
    credential: &'a serde_json::Value,
}

#[derive(Deserialize)]
struct InitialPasskeyFinishResponse {
    credential_id: String,
    recovery_codes: Vec<String>,
}

#[derive(Serialize)]
struct ChangePasswordRequest<'a> {
    current_password: &'a str,
    new_password: &'a str,
}

#[derive(Serialize)]
struct RefreshRequest<'a> {
    refresh_token: &'a str,
}

#[derive(Serialize)]
struct ReauthenticateRequest<'a> {
    factor_id: &'a str,
    code: &'a str,
}

#[derive(Serialize)]
struct AuthenticatedTotpBegin<'a> {
    display_name: &'a str,
}

#[derive(Serialize)]
struct AuthenticatedTotpConfirm<'a> {
    credential_id: &'a str,
    code: &'a str,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Deserialize)]
struct ErrorDetail {
    code: String,
    message_key: String,
}

pub struct AccountClient {
    base_url: Url,
    agent: ureq::Agent,
}

impl AccountClient {
    /// Reads AMETHYS_ACCOUNT_API_URL, defaulting to the planned public Amethys
    /// Launcher API origin. Local and staging environments can override it.
    pub fn from_env() -> Result<Self, AccountApiError> {
        let value = std::env::var("AMETHYS_ACCOUNT_API_URL")
            .unwrap_or_else(|_| DEFAULT_ACCOUNT_API_URL.to_owned());
        Self::new(&value)
    }

    pub fn new(base_url: &str) -> Result<Self, AccountApiError> {
        let raw_authority_contains_userinfo = base_url
            .split_once("://")
            .and_then(|(_, rest)| rest.split('/').next())
            .is_some_and(|authority| authority.contains('@'));
        if raw_authority_contains_userinfo {
            return Err(error(None, "account_api.l_adresse_du_service_de_compte"));
        }
        let base_url = Url::parse(base_url)
            .map_err(|_| error(None, "account_api.l_adresse_du_service_de_compte_2"))?;
        validate_base_url(&base_url)?;
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_read(REQUEST_TIMEOUT)
            .timeout_write(REQUEST_TIMEOUT)
            .redirects(0)
            .build();
        Ok(Self { base_url, agent })
    }

    /// Checks the public readiness endpoint without sending credentials.
    /// A successful result means the API and its PostgreSQL dependency are ready.
    pub fn check_connection(&self) -> Result<(), AccountApiError> {
        #[derive(Deserialize)]
        struct Readiness {
            status: String,
            service: String,
        }

        let url = self
            .base_url
            .join("health/ready")
            .map_err(|_| error(None, "account_api.impossible_de_construire_l_adresse_du"))?;
        let response = match self
            .agent
            .get(url.as_str())
            .set("Accept", "application/json")
            .set(
                "User-Agent",
                concat!("Amethys-Launcher/", env!("CARGO_PKG_VERSION")),
            )
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(status, _)) => {
                return Err(AccountApiError {
                    status: Some(status),
                    code: None,
                    message_key: None,
                    message: if status == 503 {
                        crate::locale::t("account_api.le_serveur_de_comptes_est_joignable")
                    } else {
                        message_for_status(status)
                    },
                });
            }
            Err(_) => {
                return Err(error(
                    None,
                    "account_api.impossible_de_joindre_le_serveur_de",
                ))
            }
        };
        if response.status() != 200 {
            return Err(error(
                Some(response.status()),
                "account_api.le_serveur_de_comptes_a_renvoye",
            ));
        }
        let mut body = Vec::new();
        response
            .into_reader()
            .take(1024)
            .read_to_end(&mut body)
            .map_err(|_| error(None, "account_api.impossible_de_lire_l_etat_du"))?;
        let readiness: Readiness = serde_json::from_slice(&body)
            .map_err(|_| error(None, "account_api.la_reponse_de_disponibilite_du_serveur"))?;
        if readiness.status != "ready" || readiness.service != "amethys-account-server" {
            return Err(error(None, "account_api.le_serveur_de_comptes_n_a"));
        }
        Ok(())
    }

    pub fn register(&self, email: &str, password: &str) -> Result<Accepted, AccountApiError> {
        self.post("accounts", &Credentials { email, password }, None)
    }

    pub fn check_handle(&self, handle: &str) -> Result<HandleAvailability, AccountApiError> {
        self.post("accounts/handles/check", &HandleCheck { handle }, None)
    }

    pub fn register_with_profile(
        &self,
        email: &str,
        password: &str,
        display_name: &str,
        handle: &str,
    ) -> Result<Accepted, AccountApiError> {
        self.post(
            "accounts",
            &Registration {
                email,
                password,
                display_name,
                handle,
            },
            None,
        )
    }

    /// Register with personal details collected during the account onboarding flow.
    /// The server stores only the selected age band, not a birth date.
    #[allow(clippy::too_many_arguments)]
    pub fn register_with_personal_profile(
        &self,
        email: &str,
        password: &str,
        display_name: &str,
        handle: &str,
        first_name: &str,
        last_name: &str,
        age_band: &str,
    ) -> Result<Accepted, AccountApiError> {
        self.post(
            "accounts",
            &RegistrationWithPersonalProfile {
                email,
                password,
                display_name,
                handle,
                first_name,
                last_name,
                age_band,
            },
            None,
        )
    }

    pub fn resend_verification(&self, email: &str) -> Result<Accepted, AccountApiError> {
        self.post("accounts/email/resend", &Email { email }, None)
    }

    pub fn verify_email(
        &self,
        email: &str,
        code: &str,
    ) -> Result<OnboardingToken, AccountApiError> {
        self.post(
            "accounts/email/verify",
            &EmailVerificationCode { email, code },
            None,
        )
    }

    /// Request a password-reset email. The server deliberately returns the
    /// same accepted response for existing and unknown email addresses.
    pub fn request_password_reset(&self, email: &str) -> Result<Accepted, AccountApiError> {
        self.post("accounts/password/reset/request", &Email { email }, None)
    }

    /// Consume a one-time email proof and replace the password. All active
    /// sessions are revoked by the server on successful completion.
    pub fn confirm_password_reset(
        &self,
        token: &str,
        new_password: &str,
    ) -> Result<(), AccountApiError> {
        self.post_empty(
            "accounts/password/reset/confirm",
            &PasswordResetConfirm {
                token,
                new_password,
            },
            None,
        )
    }

    pub fn renew_initial_mfa(
        &self,
        email: &str,
        password: &str,
    ) -> Result<OnboardingToken, AccountApiError> {
        self.post(
            "accounts/mfa/totp/bootstrap",
            &BootstrapCredentials { email, password },
            None,
        )
    }

    pub fn begin_initial_totp(
        &self,
        onboarding_token: &str,
        display_name: &str,
        account_label: &str,
    ) -> Result<TotpEnrollment, AccountApiError> {
        self.post(
            "accounts/mfa/totp/begin",
            &InitialTotpBegin {
                onboarding_token,
                display_name,
                account_label,
            },
            None,
        )
    }

    pub fn confirm_initial_totp(
        &self,
        onboarding_token: &str,
        credential_id: &str,
        code: &str,
    ) -> Result<(), AccountApiError> {
        self.post_empty(
            "accounts/mfa/totp/confirm",
            &InitialTotpConfirm {
                onboarding_token,
                credential_id,
                code,
            },
            None,
        )
    }

    pub fn login(
        &self,
        email: &str,
        password: &str,
        device_name: Option<&str>,
    ) -> Result<LoginChallenge, AccountApiError> {
        self.post(
            "auth/login",
            &LoginRequest {
                email,
                password,
                device_name,
            },
            None,
        )
    }

    /// Begin a WebAuthn assertion after the password challenge. Ceremony
    /// options are transient and must not be persisted by the desktop client.
    pub fn begin_passkey_login(
        &self,
        challenge: &LoginChallenge,
    ) -> Result<PasskeyCeremony, AccountApiError> {
        self.post(
            "auth/mfa/webauthn/login/begin",
            &PasskeyLoginBeginRequest {
                challenge_id: &challenge.challenge_id,
                pre_auth_session_id: &challenge.pre_auth_session_id,
                pre_auth_token: &challenge.pre_auth_token,
            },
            None,
        )
    }

    /// Finish a browser/platform WebAuthn assertion and exchange it for a
    /// session. The assertion is passed through unchanged to the verifier.
    pub fn finish_passkey_login(
        &self,
        challenge: &LoginChallenge,
        passkey_challenge_id: &str,
        credential: &serde_json::Value,
        device_name: Option<&str>,
    ) -> Result<SessionTokens, AccountApiError> {
        self.post(
            "auth/mfa/webauthn/login/finish",
            &PasskeyLoginFinishRequest {
                challenge_id: passkey_challenge_id,
                pre_auth_session_id: &challenge.pre_auth_session_id,
                pre_auth_token: &challenge.pre_auth_token,
                credential,
                device_name,
            },
            None,
        )
    }

    pub fn verify_login_totp(
        &self,
        challenge: &LoginChallenge,
        factor_id: &str,
        code: &str,
        device_name: Option<&str>,
    ) -> Result<SessionTokens, AccountApiError> {
        self.post(
            "auth/mfa/totp/verify",
            &LoginTotpRequest {
                challenge_id: &challenge.challenge_id,
                pre_auth_session_id: &challenge.pre_auth_session_id,
                pre_auth_token: &challenge.pre_auth_token,
                factor_id,
                code,
                device_name,
            },
            None,
        )
    }

    /// Complete password login with a one-time recovery code.
    pub fn verify_login_recovery(
        &self,
        challenge: &LoginChallenge,
        code: &str,
        device_name: Option<&str>,
    ) -> Result<SessionTokens, AccountApiError> {
        let recovery = challenge
            .recovery_challenge
            .as_ref()
            .ok_or_else(|| error(None, "account_api.aucun_code_de_recuperation_n_est"))?;
        self.post(
            "auth/mfa/recovery/verify",
            &RecoveryLoginRequest {
                challenge_id: &recovery.challenge_id,
                pre_auth_session_id: &recovery.pre_auth_session_id,
                pre_auth_token: &challenge.pre_auth_token,
                code,
                device_name,
            },
            None,
        )
    }

    /// Generate a replacement set after recent MFA reauthentication.
    /// The returned plaintext codes are shown once and must not be persisted.
    pub fn regenerate_recovery_codes(
        &self,
        access_token: &str,
    ) -> Result<RecoveryCodes, AccountApiError> {
        self.post(
            "auth/mfa/recovery-codes",
            &serde_json::json!({}),
            Some(access_token),
        )
    }

    /// Change the account password after a fresh TOTP step-up.
    /// The server revokes every other active session atomically.
    /// Request a new email address. A one-time proof is sent to the new address;
    /// the server requires recent MFA and retains the current session on success.
    pub fn request_email_change(
        &self,
        access_token: &str,
        new_email: &str,
    ) -> Result<EmailChangeAccepted, AccountApiError> {
        self.post(
            "auth/email/change/request",
            &EmailChangeRequest { new_email },
            Some(access_token),
        )
    }

    /// Confirm an email change with the one-time proof delivered to the new address.
    pub fn confirm_email_change(
        &self,
        access_token: &str,
        token: &str,
    ) -> Result<(), AccountApiError> {
        self.post_empty(
            "auth/email/change/confirm",
            &EmailChangeConfirm { token },
            Some(access_token),
        )
    }

    pub fn account_profile(&self, access_token: &str) -> Result<AccountProfile, AccountApiError> {
        self.get("account/profile", Some(access_token))
    }

    pub fn update_account_display_name(
        &self,
        access_token: &str,
        display_name: &str,
    ) -> Result<(), AccountApiError> {
        self.send(
            "PATCH",
            "account/profile",
            Some(&UpdateProfileRequest { display_name }),
            Some(access_token),
        )?;
        Ok(())
    }

    /// Fetches the Amethys-native social profile. It does not depend on a
    /// linked Steam/Epic/GOG account.
    pub fn social_profile(&self, access_token: &str) -> Result<SocialProfile, AccountApiError> {
        self.get("account/social-profile", Some(access_token))
    }

    pub fn update_social_profile(
        &self,
        access_token: &str,
        update: &SocialProfileUpdate<'_>,
    ) -> Result<(), AccountApiError> {
        self.send(
            "PUT",
            "account/social-profile",
            Some(update),
            Some(access_token),
        )?;
        Ok(())
    }

    /// Uploads a PNG/JPEG avatar or banner to the account service.
    /// The server validates, decodes, resizes and re-encodes the image.
    pub fn upload_profile_asset(
        &self,
        access_token: &str,
        kind: ProfileAssetKind,
        content_type: &str,
        bytes: &[u8],
    ) -> Result<String, AccountApiError> {
        if bytes.is_empty()
            || bytes.len() > kind.max_bytes()
            || !matches!(content_type, "image/png" | "image/jpeg")
        {
            return Err(error(None, "account_api.le_fichier_image_est_invalide_ou"));
        }
        if access_token.is_empty()
            || access_token.len() > 256
            || !access_token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        {
            return Err(error(None, "account_api.la_session_de_compte_est_invalide"));
        }

        let url = self.endpoint(&format!("account/social-profile/assets/{}", kind.as_str()))?;
        let authorization = Zeroizing::new(format!("Bearer {access_token}"));
        let response = self
            .agent
            .put(&url)
            .set("Authorization", authorization.as_str())
            .set("Accept", "application/json")
            .set("Content-Type", content_type)
            .set(
                "User-Agent",
                concat!("Amethys-Launcher/", env!("CARGO_PKG_VERSION")),
            )
            .send_bytes(bytes);

        let response = match response {
            Ok(response) => response,
            Err(ureq::Error::Status(status, response)) => {
                let mut body = Zeroizing::new(Vec::new());
                let _ = response
                    .into_reader()
                    .take(MAX_RESPONSE_BYTES + 1)
                    .read_to_end(&mut body);
                let parsed = if body.len() as u64 <= MAX_RESPONSE_BYTES {
                    serde_json::from_slice::<ErrorBody>(&body).ok()
                } else {
                    None
                };
                return Err(AccountApiError {
                    status: Some(status),
                    code: parsed.as_ref().map(|value| value.error.code.clone()),
                    message_key: parsed.as_ref().map(|value| value.error.message_key.clone()),
                    message: match parsed.as_ref().map(|value| value.error.code.as_str()) {
                        Some("ACCOUNT_EMAIL_ALREADY_USED") => {
                            crate::locale::t("account_api.cette_adresse_e_mail_est_deja")
                        }
                        Some("ACCOUNT_REGISTRATION_INVALID") => {
                            crate::locale::t("account_api.adresse_e_mail_invalide_verifie_le")
                        }
                        _ => message_for_status(status),
                    },
                });
            }
            Err(_) => {
                return Err(error(
                    None,
                    "account_api.impossible_de_joindre_le_service_de",
                ));
            }
        };
        let status = response.status();
        if (300..400).contains(&status) {
            return Err(AccountApiError {
                status: Some(status),
                code: None,
                message_key: None,
                message: crate::locale::t("account_api.le_service_de_compte_a_tente"),
            });
        }
        let mut body = Zeroizing::new(Vec::new());
        response
            .into_reader()
            .take(MAX_RESPONSE_BYTES + 1)
            .read_to_end(&mut body)
            .map_err(|_| error(None, "account_api.impossible_de_lire_la_reponse_du"))?;
        if body.len() as u64 > MAX_RESPONSE_BYTES {
            return Err(error(None, "account_api.la_reponse_du_service_de_compte"));
        }
        let parsed: ProfileAssetUploadResponse = serde_json::from_slice(&body)
            .map_err(|_| error(None, "account_api.la_reponse_du_service_de_compte_2"))?;
        Ok(parsed.asset_key)
    }

    pub fn delete_profile_asset(
        &self,
        access_token: &str,
        kind: ProfileAssetKind,
    ) -> Result<(), AccountApiError> {
        self.send::<serde_json::Value>(
            "DELETE",
            &format!("account/social-profile/assets/{}", kind.as_str()),
            None,
            Some(access_token),
        )?;
        Ok(())
    }

    pub fn public_social_profile(
        &self,
        access_token: &str,
        handle: &str,
    ) -> Result<SocialProfile, AccountApiError> {
        validate_social_handle(handle)?;
        self.get(&format!("profiles/{handle}"), Some(access_token))
    }

    /// Downloads a public profile image through the visibility-checked asset route.
    /// The server authorizes the owner/friend/public viewer before returning PNG bytes.
    pub fn public_profile_asset(
        &self,
        access_token: Option<&str>,
        handle: &str,
        kind: ProfileAssetKind,
    ) -> Result<Vec<u8>, AccountApiError> {
        validate_social_handle(handle)?;
        let url = self.endpoint(&format!("profiles/{handle}/assets/{}", kind.as_str()))?;
        let mut request = self.agent.get(&url).set("Accept", "image/png").set(
            "User-Agent",
            concat!("Amethys-Launcher/", env!("CARGO_PKG_VERSION")),
        );
        let authorization = access_token.map(|token| Zeroizing::new(format!("Bearer {token}")));
        if let Some(value) = authorization.as_ref() {
            request = request.set("Authorization", value.as_str());
        }
        let response = match request.call() {
            Ok(response) => response,
            Err(ureq::Error::Status(404, _)) => {
                return Err(error(Some(404), "account_api.image_de_profil_introuvable"));
            }
            Err(ureq::Error::Status(status, _)) => {
                return Err(error(
                    Some(status),
                    "account_api.le_service_de_compte_a_renvoye",
                ));
            }
            Err(_) => {
                return Err(error(
                    None,
                    "account_api.impossible_de_joindre_le_service_de",
                ))
            }
        };
        if response.status() != 200 {
            return Err(error(
                Some(response.status()),
                "account_api.le_service_de_compte_a_renvoye",
            ));
        }
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(32 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| error(None, "account_api.impossible_de_lire_la_reponse_du"))?;
        if bytes.is_empty() || bytes.len() > 32 * 1024 * 1024 {
            return Err(error(None, "account_api.la_reponse_du_service_de_compte"));
        }
        Ok(bytes)
    }

    pub fn public_profile_gaming(
        &self,
        access_token: Option<&str>,
        handle: &str,
    ) -> Result<ProfileGaming, AccountApiError> {
        validate_social_handle(handle)?;
        self.get(&format!("profiles/{handle}/gaming"), access_token)
    }

    pub fn public_social_profile_anonymous(
        &self,
        handle: &str,
    ) -> Result<SocialProfile, AccountApiError> {
        validate_social_handle(handle)?;
        self.get(&format!("profiles/{handle}"), None)
    }

    pub fn record_game_session(
        &self,
        access_token: &str,
        session_id: Uuid,
        external_game_id: &str,
        game_title: &str,
        started_at_unix: i64,
        ended_at_unix: i64,
    ) -> Result<(), AccountApiError> {
        let game_id = external_game_id.trim();
        let title = game_title.trim();
        if session_id.is_nil()
            || game_id.is_empty()
            || game_id.len() > 256
            || game_id.chars().any(char::is_control)
            || title.is_empty()
            || title.chars().count() > 200
            || title.chars().any(char::is_control)
            || started_at_unix <= 0
            || ended_at_unix <= started_at_unix
            || ended_at_unix.saturating_sub(started_at_unix) > 86_400
        {
            return Err(error(None, "account_api.la_session_de_jeu_est_invalide"));
        }
        self.post_empty(
            "account/game-activity/sessions",
            &RecordGameSessionRequest {
                session_id,
                external_game_id: game_id,
                game_title: title,
                started_at_unix,
                ended_at_unix,
            },
            Some(access_token),
        )
    }

    pub fn game_activity(
        &self,
        access_token: &str,
    ) -> Result<Vec<GameActivityEntry>, AccountApiError> {
        self.get("account/game-activity", Some(access_token))
    }

    pub fn families(&self, access_token: &str) -> Result<Vec<FamilyMember>, AccountApiError> {
        self.get("account/families", Some(access_token))
    }

    /// Downloads the authenticated account export as JSON. The caller must persist it
    /// only after an explicit user action; the server marks the response no-store.
    pub fn export_account_data(
        &self,
        access_token: &str,
    ) -> Result<serde_json::Value, AccountApiError> {
        self.get_with_limit(
            "account/export",
            Some(access_token),
            MAX_EXPORT_RESPONSE_BYTES,
        )
    }

    pub fn create_family(&self, access_token: &str) -> Result<Uuid, AccountApiError> {
        let response = self.send(
            "POST",
            "account/families",
            None::<&serde_json::Value>,
            Some(access_token),
        )?;
        let created: CreateFamilyResponse = serde_json::from_str(&response)
            .map_err(|_| error(None, "account_api.la_reponse_du_service_de_compte_2"))?;
        Ok(created.family_id)
    }

    pub fn invite_family_child(
        &self,
        access_token: &str,
        family_id: Uuid,
        handle: &str,
    ) -> Result<(), AccountApiError> {
        validate_social_handle(handle)?;
        self.post_empty(
            &format!("account/families/{family_id}/children"),
            &InviteFamilyChildRequest { handle },
            Some(access_token),
        )
    }

    pub fn accept_family_invitation(
        &self,
        access_token: &str,
        family_id: Uuid,
    ) -> Result<(), AccountApiError> {
        self.send(
            "POST",
            &format!("account/families/{family_id}/accept"),
            None::<&serde_json::Value>,
            Some(access_token),
        )?;
        Ok(())
    }

    pub fn decline_family_invitation(
        &self,
        access_token: &str,
        family_id: Uuid,
    ) -> Result<(), AccountApiError> {
        self.send(
            "POST",
            &format!("account/families/{family_id}/decline"),
            None::<&serde_json::Value>,
            Some(access_token),
        )?;
        Ok(())
    }

    pub fn update_family_child_policy(
        &self,
        access_token: &str,
        family_id: Uuid,
        child_account_id: Uuid,
        policy: &FamilyChildPolicy,
    ) -> Result<(), AccountApiError> {
        self.send(
            "PUT",
            &format!("account/families/{family_id}/children/{child_account_id}/policy"),
            Some(policy),
            Some(access_token),
        )?;
        Ok(())
    }

    pub fn remove_family_child(
        &self,
        access_token: &str,
        family_id: Uuid,
        child_account_id: Uuid,
    ) -> Result<(), AccountApiError> {
        self.delete(
            &format!("account/families/{family_id}/children/{child_account_id}"),
            access_token,
        )
    }

    pub fn friends(&self, access_token: &str) -> Result<Vec<FriendSummary>, AccountApiError> {
        self.get("account/friends", Some(access_token))
    }

    pub fn friend_requests(
        &self,
        access_token: &str,
    ) -> Result<Vec<FriendRequestSummary>, AccountApiError> {
        self.get("account/friend-requests", Some(access_token))
    }

    pub fn request_friend(&self, access_token: &str, handle: &str) -> Result<(), AccountApiError> {
        self.friend_action(access_token, handle, "POST", "")
    }

    pub fn accept_friend(&self, access_token: &str, handle: &str) -> Result<(), AccountApiError> {
        self.friend_action(access_token, handle, "POST", "/accept")
    }

    pub fn decline_friend_request(
        &self,
        access_token: &str,
        handle: &str,
    ) -> Result<(), AccountApiError> {
        self.friend_action(access_token, handle, "POST", "/decline")
    }

    pub fn remove_friend(&self, access_token: &str, handle: &str) -> Result<(), AccountApiError> {
        self.friend_action(access_token, handle, "DELETE", "")
    }

    pub fn block_friend(&self, access_token: &str, handle: &str) -> Result<(), AccountApiError> {
        self.friend_action(access_token, handle, "POST", "/block")
    }

    pub fn unblock_friend(&self, access_token: &str, handle: &str) -> Result<(), AccountApiError> {
        self.friend_action(access_token, handle, "POST", "/unblock")
    }

    fn friend_action(
        &self,
        access_token: &str,
        handle: &str,
        method: &str,
        suffix: &str,
    ) -> Result<(), AccountApiError> {
        validate_social_handle(handle)?;
        self.send(
            method,
            &format!("account/friends/{handle}{suffix}"),
            None::<&serde_json::Value>,
            Some(access_token),
        )?;
        Ok(())
    }

    pub fn change_password(
        &self,
        access_token: &str,
        current_password: &str,
        new_password: &str,
    ) -> Result<(), AccountApiError> {
        self.post_empty(
            "auth/password/change",
            &ChangePasswordRequest {
                current_password,
                new_password,
            },
            Some(access_token),
        )
    }

    /// Reuse the same request ID only when retrying this exact refresh attempt.
    pub fn refresh(
        &self,
        refresh_token: &str,
        request_id: Uuid,
    ) -> Result<SessionTokens, AccountApiError> {
        if request_id.is_nil() {
            return Err(error(
                None,
                "account_api.l_identifiant_de_renouvellement_est_invalide",
            ));
        }
        let request_id = request_id.to_string();
        let response = self.send_with_header(
            "POST",
            "auth/refresh",
            Some(&RefreshRequest { refresh_token }),
            None,
            Some(("Idempotency-Key", request_id.as_str())),
        )?;
        serde_json::from_str(&response)
            .map_err(|_| error(None, "account_api.la_reponse_du_service_de_compte_2"))
    }

    pub fn logout(&self, access_token: &str) -> Result<(), AccountApiError> {
        self.post_empty("auth/logout", &serde_json::json!({}), Some(access_token))
    }

    pub fn factors(&self, access_token: &str) -> Result<Vec<MfaFactor>, AccountApiError> {
        self.get("auth/mfa/factors", Some(access_token))
    }

    pub fn begin_initial_passkey_enrollment(
        &self,
        onboarding_token: &str,
        display_name: &str,
    ) -> Result<PasskeyCeremony, AccountApiError> {
        self.post(
            "accounts/mfa/passkey/begin",
            &InitialPasskeyBeginRequest {
                onboarding_token,
                display_name,
            },
            None,
        )
    }

    pub fn finish_initial_passkey_enrollment(
        &self,
        onboarding_token: &str,
        challenge_id: &str,
        credential: &serde_json::Value,
    ) -> Result<RecoveryCodes, AccountApiError> {
        let response: InitialPasskeyFinishResponse = self.post(
            "accounts/mfa/passkey/finish",
            &InitialPasskeyFinishRequest {
                onboarding_token,
                challenge_id,
                credential,
            },
            None,
        )?;
        let _credential_id = response.credential_id;
        Ok(RecoveryCodes {
            codes: response.recovery_codes,
        })
    }

    pub fn begin_passkey_enrollment(
        &self,
        access_token: &str,
        display_name: &str,
    ) -> Result<PasskeyCeremony, AccountApiError> {
        self.post(
            "auth/mfa/webauthn/enroll/begin",
            &PasskeyEnrollmentBeginRequest { display_name },
            Some(access_token),
        )
    }

    pub fn finish_passkey_enrollment(
        &self,
        access_token: &str,
        challenge_id: &str,
        credential: &serde_json::Value,
    ) -> Result<String, AccountApiError> {
        let response: PasskeyEnrollmentResult = self.post(
            "auth/mfa/webauthn/enroll/finish",
            &PasskeyEnrollmentFinishRequest {
                challenge_id,
                credential,
            },
            Some(access_token),
        )?;
        Ok(response.credential_id)
    }

    pub fn passkey_factors(
        &self,
        access_token: &str,
    ) -> Result<Vec<PasskeyFactor>, AccountApiError> {
        self.get("auth/mfa/webauthn/factors", Some(access_token))
    }

    pub fn revoke_passkey_factor(
        &self,
        access_token: &str,
        credential_id: &str,
    ) -> Result<(), AccountApiError> {
        if !is_canonical_uuid(credential_id) {
            return Err(error(
                None,
                "account_api.l_identifiant_du_passkey_est_invalide",
            ));
        }
        self.delete(
            &format!("auth/mfa/webauthn/factors/{credential_id}"),
            access_token,
        )
    }

    pub fn reauthenticate_totp(
        &self,
        access_token: &str,
        factor_id: &str,
        code: &str,
    ) -> Result<i64, AccountApiError> {
        let response: ReauthenticationResponse = self.post(
            "auth/mfa/totp/reauthenticate",
            &ReauthenticateRequest { factor_id, code },
            Some(access_token),
        )?;
        Ok(response.mfa_authenticated_at_unix)
    }

    /// Begin adding another TOTP factor after recent MFA reauthentication.
    /// The provisioning URI is returned once and must never be persisted.
    pub fn begin_totp_factor(
        &self,
        access_token: &str,
        display_name: &str,
    ) -> Result<TotpEnrollment, AccountApiError> {
        self.post(
            "auth/mfa/totp/enroll/begin",
            &AuthenticatedTotpBegin { display_name },
            Some(access_token),
        )
    }

    /// Confirm a pending TOTP factor while the session's MFA step-up is fresh.
    pub fn confirm_totp_factor(
        &self,
        access_token: &str,
        credential_id: &str,
        code: &str,
    ) -> Result<(), AccountApiError> {
        self.post_empty(
            "auth/mfa/totp/enroll/confirm",
            &AuthenticatedTotpConfirm {
                credential_id,
                code,
            },
            Some(access_token),
        )
    }

    /// Revoke a TOTP factor. The server refuses to remove the account's last
    /// active factor and requires a recent MFA-authenticated session.
    pub fn revoke_totp_factor(
        &self,
        access_token: &str,
        credential_id: &str,
    ) -> Result<(), AccountApiError> {
        if !is_canonical_uuid(credential_id) {
            return Err(error(None, "account_api.l_identifiant_du_facteur_mfa_est"));
        }
        self.delete(&format!("auth/mfa/factors/{credential_id}"), access_token)
    }

    pub fn sessions(&self, access_token: &str) -> Result<Vec<SessionSummary>, AccountApiError> {
        self.get("sessions", Some(access_token))
    }

    pub fn revoke_session(
        &self,
        access_token: &str,
        session_id: &str,
    ) -> Result<(), AccountApiError> {
        if !is_canonical_uuid(session_id) {
            return Err(error(
                None,
                "account_api.l_identifiant_de_session_est_invalide",
            ));
        }
        self.delete(&format!("sessions/{session_id}"), access_token)
    }

    pub fn revoke_other_sessions(
        &self,
        access_token: &str,
    ) -> Result<RevokedSessions, AccountApiError> {
        self.post(
            "sessions/revoke-others",
            &serde_json::json!({}),
            Some(access_token),
        )
    }

    fn endpoint(&self, path: &str) -> Result<String, AccountApiError> {
        let path = path.trim_start_matches('/');
        self.base_url
            .join(&format!("{API_PREFIX}{path}"))
            .map(|url| url.to_string())
            .map_err(|_| error(None, "account_api.impossible_de_construire_l_adresse_du"))
    }

    fn post<T: DeserializeOwned, B: Serialize>(
        &self,
        path: &str,
        body: &B,
        bearer: Option<&str>,
    ) -> Result<T, AccountApiError> {
        let response = self.send("POST", path, Some(body), bearer)?;
        serde_json::from_str(&response)
            .map_err(|_| error(None, "account_api.la_reponse_du_service_de_compte_2"))
    }

    fn post_empty<B: Serialize>(
        &self,
        path: &str,
        body: &B,
        bearer: Option<&str>,
    ) -> Result<(), AccountApiError> {
        self.send("POST", path, Some(body), bearer)?;
        Ok(())
    }

    fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        bearer: Option<&str>,
    ) -> Result<T, AccountApiError> {
        let response = self.send::<serde_json::Value>("GET", path, None, bearer)?;
        serde_json::from_str(&response)
            .map_err(|_| error(None, "account_api.la_reponse_du_service_de_compte_2"))
    }

    fn get_with_limit<T: DeserializeOwned>(
        &self,
        path: &str,
        bearer: Option<&str>,
        response_limit: u64,
    ) -> Result<T, AccountApiError> {
        let response =
            self.send_with_limit::<serde_json::Value>("GET", path, None, bearer, response_limit)?;
        serde_json::from_str(&response)
            .map_err(|_| error(None, "account_api.la_reponse_du_service_de_compte_2"))
    }

    fn delete(&self, path: &str, bearer: &str) -> Result<(), AccountApiError> {
        self.send::<serde_json::Value>("DELETE", path, None, Some(bearer))?;
        Ok(())
    }

    fn send<B: Serialize>(
        &self,
        method: &str,
        path: &str,
        body: Option<&B>,
        bearer: Option<&str>,
    ) -> Result<Zeroizing<String>, AccountApiError> {
        self.send_with_header(method, path, body, bearer, None)
    }

    fn send_with_limit<B: Serialize>(
        &self,
        method: &str,
        path: &str,
        body: Option<&B>,
        bearer: Option<&str>,
        response_limit: u64,
    ) -> Result<Zeroizing<String>, AccountApiError> {
        self.send_with_header_limit(method, path, body, bearer, None, response_limit)
    }

    fn send_with_header<B: Serialize>(
        &self,
        method: &str,
        path: &str,
        body: Option<&B>,
        bearer: Option<&str>,
        extra_header: Option<(&str, &str)>,
    ) -> Result<Zeroizing<String>, AccountApiError> {
        self.send_with_header_limit(method, path, body, bearer, extra_header, MAX_RESPONSE_BYTES)
    }

    fn send_with_header_limit<B: Serialize>(
        &self,
        method: &str,
        path: &str,
        body: Option<&B>,
        bearer: Option<&str>,
        extra_header: Option<(&str, &str)>,
        response_limit: u64,
    ) -> Result<Zeroizing<String>, AccountApiError> {
        let url = self.endpoint(path)?;
        let mut request = self
            .agent
            .request(method, &url)
            .set("Accept", "application/json")
            .set(
                "User-Agent",
                concat!("Amethys-Launcher/", env!("CARGO_PKG_VERSION")),
            );
        let authorization = if let Some(token) = bearer {
            if token.is_empty()
                || token.len() > 256
                || !token
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
            {
                return Err(error(None, "account_api.la_session_de_compte_est_invalide"));
            }
            Some(Zeroizing::new(format!("Bearer {token}")))
        } else {
            None
        };
        if let Some(value) = authorization.as_deref() {
            request = request.set("Authorization", value);
        }
        if let Some((name, value)) = extra_header {
            request = request.set(name, value);
        }

        let response = if let Some(body) = body {
            let encoded =
                Zeroizing::new(serde_json::to_string(body).map_err(|_| {
                    error(None, "account_api.impossible_de_preparer_la_requete_de")
                })?);
            if encoded.len() > MAX_REQUEST_BYTES {
                return Err(error(None, "account_api.la_requete_de_compte_depasse_la"));
            }
            request
                .set("Content-Type", "application/json")
                .send_string(&encoded)
        } else {
            request.call()
        };

        let response = match response {
            Ok(response) => response,
            Err(ureq::Error::Status(status, response)) => {
                let mut bytes = Zeroizing::new(Vec::new());
                let _ = response
                    .into_reader()
                    .take(MAX_RESPONSE_BYTES + 1)
                    .read_to_end(&mut bytes);
                let body = if bytes.len() as u64 <= MAX_RESPONSE_BYTES {
                    std::str::from_utf8(&bytes).unwrap_or_default()
                } else {
                    ""
                };
                let parsed = serde_json::from_str::<ErrorBody>(body).ok();
                return Err(AccountApiError {
                    status: Some(status),
                    code: parsed.as_ref().map(|value| value.error.code.clone()),
                    message_key: parsed.map(|value| value.error.message_key),
                    message: message_for_status(status),
                });
            }
            Err(_) => {
                return Err(error(
                    None,
                    "account_api.impossible_de_joindre_le_service_de",
                ));
            }
        };

        let status = response.status();
        if (300..400).contains(&status) {
            return Err(AccountApiError {
                status: Some(status),
                code: None,
                message_key: None,
                message: crate::locale::t("account_api.le_service_de_compte_a_tente"),
            });
        }

        let mut bytes = Zeroizing::new(Vec::new());
        response
            .into_reader()
            .take(response_limit + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| error(None, "account_api.impossible_de_lire_la_reponse_du"))?;
        if bytes.len() as u64 > response_limit {
            return Err(error(None, "account_api.la_reponse_du_service_de_compte"));
        }
        let body = String::from_utf8(std::mem::take(&mut *bytes))
            .map_err(|_| error(None, "account_api.la_reponse_du_service_de_compte_3"))?;
        Ok(Zeroizing::new(body))
    }
}

/// Accepts only a canonical UUID path segment returned by the account API.
/// This prevents untrusted identifiers from changing DELETE route paths.
fn is_canonical_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

fn validate_social_handle(handle: &str) -> Result<(), AccountApiError> {
    if !(3..=24).contains(&handle.chars().count())
        || !handle
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return Err(error(
            None,
            "account_api.le_pseudonyme_amethys_est_invalide",
        ));
    }
    Ok(())
}

fn validate_base_url(url: &Url) -> Result<(), AccountApiError> {
    let local = match url.host() {
        Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    };
    if url.scheme() != "https" && !(local && url.scheme() == "http") {
        return Err(error(
            None,
            "account_api.le_service_de_compte_doit_utiliser",
        ));
    }
    if url.username() != ""
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(error(None, "account_api.l_adresse_du_service_de_compte_3"));
    }
    Ok(())
}

fn message_for_status(status: u16) -> String {
    match status {
        400 => crate::locale::t("account_api.certaines_informations_sont_invalides"),
        401 => crate::locale::t("account_api.identifiants_code_ou_jeton_invalide"),
        403 => crate::locale::t("account_api.une_authentification_recente_est_necessaire"),
        404 => crate::locale::t("account_api.cette_session_n_existe_plus"),
        409 => crate::locale::t("account_api.une_operation_de_securite_est_deja"),
        429 => crate::locale::t("account_api.trop_de_tentatives_reessaie_dans_quelques"),
        503 => crate::locale::t("account_api.le_service_de_compte_est_temporairement"),
        _ => crate::locale::t("account_api.le_service_de_compte_a_rencontre"),
    }
}

fn error(status: Option<u16>, message: &str) -> AccountApiError {
    AccountApiError {
        status,
        code: None,
        message_key: None,
        message: crate::locale::t(message),
    }
}

/// Runs a passkey ceremony using the native Windows WebAuthn API on Windows.
/// Windows Hello displays its trusted system UI; no browser or hosted bridge page
/// is opened. Other desktop platforms continue to use the protected browser bridge.
#[cfg(target_os = "windows")]
pub fn perform_browser_webauthn(
    mode: &str,
    options: &serde_json::Value,
) -> Result<serde_json::Value, AccountApiError> {
    perform_windows_native_webauthn(mode, options)
}

#[cfg(not(target_os = "windows"))]
pub fn perform_browser_webauthn(
    mode: &str,
    options: &serde_json::Value,
) -> Result<serde_json::Value, AccountApiError> {
    perform_browser_webauthn_bridge(mode, options)
}

#[cfg(target_os = "windows")]
fn perform_windows_native_webauthn(
    mode: &str,
    options: &serde_json::Value,
) -> Result<serde_json::Value, AccountApiError> {
    use webauthn_authenticator_rs::{
        prelude::{CreationChallengeResponse, RequestChallengeResponse},
        win10::Win10,
        WebauthnAuthenticator,
    };

    if !matches!(mode, "get" | "create") {
        return Err(error(None, "Le type de cérémonie passkey est invalide."));
    }

    // This must match WEBAUTHN_RP_ORIGIN on the account server. It is used to
    // construct clientDataJSON and is not a URL that Windows needs to visit.
    let origin_text = std::env::var("AMETHYS_PASSKEY_WEB_ORIGIN")
        .or_else(|_| std::env::var("WEBAUTHN_RP_ORIGIN"))
        .map_err(|_| {
            error(
                None,
                "Configure AMETHYS_PASSKEY_WEB_ORIGIN avec la valeur exacte de WEBAUTHN_RP_ORIGIN du serveur.",
            )
        })?;
    let origin = Url::parse(&origin_text)
        .map_err(|_| error(None, "L'origine WebAuthn configurée est invalide."))?;
    if !origin.username().is_empty()
        || origin.password().is_some()
        || origin.query().is_some()
        || origin.fragment().is_some()
        || origin.path() != "/"
        || !(origin.scheme() == "https"
            || (origin.scheme() == "http"
                && matches!(
                    origin.host_str(),
                    Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
                )))
    {
        return Err(error(
            None,
            "L'origine WebAuthn doit être une origine HTTPS valide.",
        ));
    }

    // In webauthn-authenticator-rs 0.6, WebauthnAuthenticator is a
    // security-checking trait implemented by authenticator backends.
    // Win10 itself is the concrete backend; call the trait methods on it.
    let mut authenticator = Win10::default();
    let credential = match mode {
        "create" => {
            let ceremony: CreationChallengeResponse =
                serde_json::from_value(options.clone()).map_err(|_| {
                    error(None, "Les options d'inscription passkey reçues du serveur sont invalides.")
                })?;
            let result = authenticator.do_registration(origin, ceremony).map_err(|_| {
                error(
                    None,
                    "Windows Hello n'a pas pu créer la passkey. Vérifie Windows Hello ou recommence.",
                )
            })?;
            serde_json::to_value(result)
        }
        "get" => {
            let ceremony: RequestChallengeResponse =
                serde_json::from_value(options.clone()).map_err(|_| {
                    error(None, "Les options de connexion passkey reçues du serveur sont invalides.")
                })?;
            let result = authenticator.do_authentication(origin, ceremony).map_err(|_| {
                error(
                    None,
                    "Windows Hello n'a pas pu vérifier la passkey. Vérifie Windows Hello ou recommence.",
                )
            })?;
            serde_json::to_value(result)
        }
        _ => unreachable!(),
    }
    .map_err(|_| error(None, "Impossible de préparer la réponse WebAuthn native."))?;

    Ok(credential)
}

/// Runs a WebAuthn ceremony in the system browser and receives the credential over
/// a one-shot loopback callback. The callback validates the configured RP origin and nonce.
#[cfg(not(target_os = "windows"))]
fn perform_browser_webauthn_bridge(
    mode: &str,
    options: &serde_json::Value,
) -> Result<serde_json::Value, AccountApiError> {
    if !matches!(mode, "get" | "create") {
        return Err(error(None, "Le type de cérémonie passkey est invalide."));
    }

    let origin_text = std::env::var("AMETHYS_PASSKEY_WEB_ORIGIN")
        .or_else(|_| std::env::var("WEBAUTHN_RP_ORIGIN"))
        .unwrap_or_else(|_| "https://amethys-launcher.likounsee.com".to_owned());
    let origin = Url::parse(&origin_text)
        .map_err(|_| error(None, "L'origine WebAuthn configurée est invalide."))?;
    if !origin.username().is_empty()
        || origin.password().is_some()
        || origin.query().is_some()
        || origin.fragment().is_some()
        || origin.path() != "/"
        || !(origin.scheme() == "https"
            || (origin.scheme() == "http"
                && matches!(
                    origin.host_str(),
                    Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
                )))
    {
        return Err(error(
            None,
            "L'origine WebAuthn doit être une origine HTTPS valide.",
        ));
    }
    let origin_header = origin.origin().ascii_serialization();
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|_| error(None, "Impossible d'ouvrir le retour local du navigateur."))?;
    listener.set_nonblocking(true).map_err(|_| {
        error(
            None,
            "Impossible de préparer le retour local du navigateur.",
        )
    })?;
    let port = listener
        .local_addr()
        .map_err(|_| error(None, "Impossible de lire le port local du navigateur."))?
        .port();
    let nonce = Uuid::new_v4().to_string();
    let callback_url = format!("http://127.0.0.1:{port}/complete");
    let payload = serde_json::json!({
        "mode": mode,
        "options": options,
        "callback_url": callback_url,
        "nonce": nonce,
    });
    let mut bridge_url = origin.join("passkey-bridge.html").map_err(|_| {
        error(
            None,
            "Impossible de construire l'adresse de la page passkey.",
        )
    })?;
    let payload_text = serde_json::to_string(&payload)
        .map_err(|_| error(None, "Impossible de préparer la demande passkey."))?;
    bridge_url.set_fragment(Some(&payload_text));
    open_system_browser(bridge_url.as_str())?;

    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                match read_loopback_request(&mut stream) {
                    Ok(request) => {
                        let response =
                            handle_loopback_request(&mut stream, request, &origin_header, &nonce);
                        if let Some(credential) = response {
                            if credential
                                .get("__cancelled")
                                .and_then(serde_json::Value::as_bool)
                                == Some(true)
                            {
                                return Err(error(
                                    None,
                                    "La passkey a été annulée ou refusée dans le navigateur.",
                                ));
                            }
                            return Ok(credential);
                        }
                    }
                    Err(_) => {
                        let _ = write_loopback_response(
                            &mut stream,
                            400,
                            &origin_header,
                            "{\"error\":\"invalid_request\"}",
                        );
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                return Err(error(None, "La communication avec le navigateur a échoué."));
            }
        }
    }

    Err(error(
        None,
        "La demande passkey a expiré. Recommence depuis le Launcher.",
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn device_label_is_a_short_printable_name() {
        let label = super::device_label();
        assert!(!label.is_empty());
        assert!(label.chars().count() <= 60);
        assert!(label.chars().all(|character| !character.is_control()));
    }

    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread::{self, JoinHandle},
    };

    fn fake_api(status: &str, body: String) -> (AccountClient, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake API");
        let address = listener.local_addr().expect("fake API address");
        let location = if status.starts_with("3") {
            "Location: http://127.0.0.1:9/should-not-be-followed\r\n"
        } else {
            ""
        };
        let response = format!(
            "HTTP/1.1 {status}\r\n{location}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept API request");
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .expect("set read timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("read request headers");
                if line.is_empty() {
                    break;
                }
                let done = line == "\r\n";
                headers.push_str(&line);
                if done {
                    break;
                }
            }
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let mut request_body = vec![0; content_length];
            reader
                .read_exact(&mut request_body)
                .expect("read request body");
            stream
                .write_all(response.as_bytes())
                .expect("write fake API response");
            format!(
                "{headers}\r\n{}",
                String::from_utf8(request_body).expect("JSON request body")
            )
        });
        (
            AccountClient::new(&format!("http://{address}")).expect("create test client"),
            server,
        )
    }

    fn test_password() -> String {
        format!("Amethys desktop test {}!", uuid::Uuid::new_v4())
    }

    fn json_body(request: &str) -> serde_json::Value {
        let (_, body) = request
            .split_once("\r\n\r\n")
            .expect("request header/body separator");
        serde_json::from_str(body).expect("request JSON")
    }

    #[test]
    fn register_uses_the_expected_http_contract() {
        let (client, server) = fake_api(
            "202 Accepted",
            r#"{"status":"accepted","message_key":"account.verification_if_eligible"}"#.into(),
        );
        let password = test_password();
        let accepted = client
            .register("person@example.test", &password)
            .expect("registration response");
        let request = server.join().expect("fake API thread");
        assert!(request.starts_with("POST /api/v1/accounts HTTP/1.1\r\n"));
        assert!(request
            .to_ascii_lowercase()
            .contains("content-type: application/json"));
        assert!(!request.to_ascii_lowercase().contains("authorization:"));
        assert_eq!(
            json_body(&request),
            serde_json::json!({
                "email": "person@example.test",
                "password": password
            })
        );
        assert_eq!(accepted.status, "accepted");
        assert_eq!(accepted.message_key, "account.verification_if_eligible");
    }

    #[test]
    fn record_game_session_uses_authenticated_idempotent_http_contract() {
        let (client, server) = fake_api("204 No Content", String::new());
        let session_id =
            Uuid::parse_str("00000000-0000-4000-8000-000000000123").expect("valid session UUID");

        client
            .record_game_session(
                "am_at_test_access",
                session_id,
                "steam:570",
                "Dota 2",
                1_700_000_000,
                1_700_000_600,
            )
            .expect("record game session");

        let request = server.join().expect("fake API thread");
        assert!(request.starts_with("POST /api/v1/account/game-activity/sessions HTTP/1.1\r\n"));
        assert!(request
            .to_ascii_lowercase()
            .contains("authorization: bearer am_at_test_access"));
        assert_eq!(
            json_body(&request),
            serde_json::json!({
                "session_id": session_id,
                "external_game_id": "steam:570",
                "game_title": "Dota 2",
                "started_at_unix": 1_700_000_000,
                "ended_at_unix": 1_700_000_600
            })
        );
    }

    #[test]
    fn record_game_session_rejects_invalid_duration_before_network_access() {
        let client = AccountClient::new("https://accounts.example.test").expect("valid API origin");
        let error = client
            .record_game_session(
                "am_at_test_access",
                Uuid::new_v4(),
                "steam:570",
                "Dota 2",
                1_700_000_600,
                1_700_000_000,
            )
            .expect_err("reversed timestamps must be rejected");
        assert_eq!(error.status, None);
        assert_eq!(
            error.message,
            crate::locale::t("account_api.la_session_de_jeu_est_invalide")
        );
    }

    #[test]
    fn structured_api_errors_keep_machine_codes_but_not_server_messages() {
        let (client, server) = fake_api(
            "401 Unauthorized",
            r#"{"error":{"code":"invalid_credentials","message_key":"auth.invalid_credentials","message":"sensitive internal detail"}}"#.into(),
        );
        let password = test_password();
        let error = client
            .register("person@example.test", &password)
            .expect_err("401 must be returned as an API error");
        let _request = server.join().expect("fake API thread");
        assert_eq!(error.status, Some(401));
        assert_eq!(error.code.as_deref(), Some("invalid_credentials"));
        assert_eq!(
            error.message_key.as_deref(),
            Some("auth.invalid_credentials")
        );
        assert!(!error.message.contains("sensitive internal detail"));
    }

    #[test]
    fn oversized_api_responses_are_rejected() {
        let (client, server) = fake_api("200 OK", "x".repeat(MAX_RESPONSE_BYTES as usize + 1));
        let password = test_password();
        let error = client
            .register("person@example.test", &password)
            .expect_err("oversized response must be rejected");
        let _request = server.join().expect("fake API thread");
        assert!(crate::locale::t(&error.message).contains("trop volumineuse"));
    }

    #[test]
    fn api_client_does_not_follow_redirects() {
        let (client, server) = fake_api(
            "302 Found",
            r#"{"status":"accepted","message_key":"account.verification_if_eligible"}"#.into(),
        );
        let password = test_password();
        let error = client
            .register("person@example.test", &password)
            .expect_err("redirects must not be followed");
        let request = server.join().expect("fake API thread");
        assert!(request.starts_with("POST /api/v1/accounts HTTP/1.1\r\n"));
        assert_eq!(error.status, Some(302));
    }

    #[test]
    fn rejects_uuid_path_segments_that_could_escape_delete_routes() {
        for value in [
            "",
            "../auth/logout",
            "00000000-0000-0000-0000-000000000000/../../auth/logout",
            "00000000-0000-0000-0000-000000000000?admin=true",
            "00000000-0000-0000-0000-00000000000g",
        ] {
            assert!(
                !is_canonical_uuid(value),
                "accepted unsafe UUID path segment: {value}"
            );
        }
        assert!(is_canonical_uuid("00000000-0000-0000-0000-000000000000"));
    }

    #[test]
    fn rejects_invalid_bearer_header_characters_before_network_access() {
        let client = AccountClient::new("https://accounts.example.test").expect("valid API origin");
        for token in [
            "am_at_valid token",
            "am_at_valid\ttoken",
            "am_at_valid\r\ntoken",
            "am_at_é",
        ] {
            let error = client
                .logout(token)
                .expect_err("invalid bearer token must be rejected");
            assert_eq!(error.status, None);
            assert_eq!(
                error.message,
                crate::locale::t("account_api.la_session_de_compte_est_invalide")
            );
        }
    }

    #[test]
    fn deserialized_sessions_keep_server_issued_refresh_request_ids() {
        let response = r#"{
            "session_id": "00000000-0000-0000-0000-000000000001",
            "access_token": "am_at_access",
            "refresh_token": "am_rt_refresh",
            "token_type": "Bearer",
            "access_expires_at_unix": 100,
            "refresh_expires_at_unix": 200,
            "refresh_request_id": "00000000-0000-4000-8000-000000000001"
        }"#;
        let first: SessionTokens =
            serde_json::from_str(response).expect("deserialize first token response");
        let second: SessionTokens =
            serde_json::from_str(response).expect("deserialize retry token response");
        let expected = Uuid::parse_str("00000000-0000-4000-8000-000000000001")
            .expect("valid server-issued request ID");
        assert_eq!(first.refresh_request_id, expected);
        assert_eq!(second.refresh_request_id, expected);
    }

    #[test]
    fn account_export_uses_authenticated_route_and_accepts_large_json_payloads() {
        let payload = "x".repeat(100_000);
        let body = serde_json::json!({
            "account": {"email": "user@example.test"},
            "large_field": payload
        })
        .to_string();
        let (client, server) = fake_api("200 OK", body);
        let exported = client
            .export_account_data("am_at_test_access")
            .expect("account export response larger than the normal API cap is accepted");
        assert_eq!(
            exported["account"]["email"].as_str(),
            Some("user@example.test")
        );
        assert_eq!(exported["large_field"].as_str().unwrap().len(), 100_000);
        let request = server.join().expect("fake API server exits");
        assert!(request.starts_with("GET /api/v1/account/export HTTP/"));
        assert!(request
            .to_ascii_lowercase()
            .contains("authorization: bearer am_at_test_access"));
    }

    #[test]
    fn production_default_uses_the_verified_account_api_origin() {
        let client = AccountClient::new(DEFAULT_ACCOUNT_API_URL)
            .expect("verified production API origin must pass HTTPS validation");
        assert_eq!(client.base_url.as_str(), "https://api.likounsee.com/");
        assert_eq!(
            client.endpoint("accounts").expect("account endpoint"),
            "https://api.likounsee.com/api/v1/accounts"
        );
    }

    #[test]
    fn production_api_requires_https() {
        assert!(AccountClient::new("http://accounts.example.test").is_err());
        assert!(AccountClient::new("https://accounts.example.test").is_ok());
    }

    #[test]
    fn localhost_http_is_allowed_for_development() {
        assert!(AccountClient::new("http://localhost:8080").is_ok());
        assert!(AccountClient::new("http://127.0.0.1:8080").is_ok());
        assert!(AccountClient::new("http://127.8.9.10:8080").is_ok());
        assert!(AccountClient::new("http://[::1]:8080").is_ok());
    }

    #[test]
    fn rejects_credentials_paths_and_query_strings_in_api_origin() {
        for value in [
            "https://user:pass@accounts.example.test",
            "https://@accounts.example.test",
            "https://accounts.example.test/nested",
            "https://accounts.example.test?debug=true",
            "https://accounts.example.test/#fragment",
        ] {
            assert!(AccountClient::new(value).is_err(), "accepted {value}");
        }
    }

    #[test]
    fn refuses_plain_http_for_non_loopback_hosts() {
        assert!(AccountClient::new("http://192.0.2.1:8080").is_err());
        assert!(AccountClient::new("http://account-server.internal").is_err());
    }
    #[test]
    fn social_handles_are_strict_ascii_path_segments() {
        assert!(super::validate_social_handle("player_123").is_ok());
        assert!(super::validate_social_handle("ABC").is_ok());
        for invalid in [
            "",
            "ab",
            "contains space",
            "../admin",
            "name/name",
            "étoile",
        ] {
            assert!(
                super::validate_social_handle(invalid).is_err(),
                "accepted {invalid}"
            );
        }
        assert!(super::validate_social_handle(&"a".repeat(25)).is_err());
    }
    #[test]
    fn readiness_check_accepts_only_the_expected_ready_service() {
        let (client, server) = fake_api(
            "200 OK",
            r#"{"status":"ready","service":"amethys-account-server"}"#.to_owned(),
        );
        client.check_connection().expect("ready API is accepted");
        let request = server.join().expect("fake API server exits");
        assert!(request.starts_with("GET /health/ready HTTP/"));
        assert!(!request.to_ascii_lowercase().contains("authorization:"));
    }

    #[test]
    fn readiness_check_rejects_an_unavailable_database() {
        let (client, server) = fake_api(
            "503 Service Unavailable",
            r#"{"status":"not_ready","service":"amethys-account-server"}"#.to_owned(),
        );
        let error = client
            .check_connection()
            .expect_err("unready API is rejected");
        assert_eq!(error.status, Some(503));
        assert!(crate::locale::t(&error.message).contains("dépendances"));
        let _ = server.join().expect("fake API server exits");
    }

    #[test]
    fn readiness_check_rejects_a_wrong_service_identity() {
        let (client, server) = fake_api(
            "200 OK",
            r#"{"status":"ready","service":"another-service"}"#.to_owned(),
        );
        assert!(client.check_connection().is_err());
        let _ = server.join().expect("fake API server exits");
    }
}

#[cfg(not(target_os = "windows"))]
fn open_system_browser(url: &str) -> Result<(), AccountApiError> {
    #[cfg(target_os = "windows")]
    let result = Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(url)
        .spawn();
    #[cfg(target_os = "macos")]
    let result = Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = Command::new("xdg-open").arg(url).spawn();

    result
        .map(|_| ())
        .map_err(|_| error(None, "Impossible d'ouvrir le navigateur par défaut."))
}

#[cfg(not(target_os = "windows"))]
struct LoopbackRequest {
    method: String,
    path: String,
    origin: Option<String>,
    body: Vec<u8>,
}

#[cfg(not(target_os = "windows"))]
fn read_loopback_request(stream: &mut TcpStream) -> std::io::Result<LoopbackRequest> {
    const HEADER_LIMIT: usize = 8192;
    const BODY_LIMIT: usize = 64 * 1024;
    let mut bytes = Vec::with_capacity(4096);
    let mut buffer = [0u8; 4096];
    let header_end = loop {
        let count = stream.read(&mut buffer)?;
        if count == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "incomplete HTTP request",
            ));
        }
        bytes.extend_from_slice(&buffer[..count]);
        if bytes.len() > HEADER_LIMIT + BODY_LIMIT {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HTTP request too large",
            ));
        }
        if let Some(index) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
        if bytes.len() > HEADER_LIMIT {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HTTP headers too large",
            ));
        }
    };
    let header_text = std::str::from_utf8(&bytes[..header_end])
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid headers"))?;
    let mut lines = header_text.split("\r\n");
    let mut request_line = lines.next().unwrap_or_default().split_whitespace();
    let method = request_line.next().unwrap_or_default().to_owned();
    let path = request_line.next().unwrap_or_default().to_owned();
    let mut origin = None;
    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("origin") {
                origin = Some(value.trim().to_owned());
            } else if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(usize::MAX);
            }
        }
    }
    if content_length > BODY_LIMIT {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "HTTP body too large",
        ));
    }
    while bytes.len() < header_end + content_length {
        let count = stream.read(&mut buffer)?;
        if count == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "incomplete HTTP body",
            ));
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    Ok(LoopbackRequest {
        method,
        path,
        origin,
        body: bytes[header_end..header_end + content_length].to_vec(),
    })
}

#[cfg(not(target_os = "windows"))]
fn handle_loopback_request(
    stream: &mut TcpStream,
    request: LoopbackRequest,
    allowed_origin: &str,
    expected_nonce: &str,
) -> Option<serde_json::Value> {
    if request.origin.as_deref() != Some(allowed_origin) {
        let _ = write_loopback_response(stream, 403, allowed_origin, "{\"error\":\"origin\"}");
        return None;
    }
    if request.method == "OPTIONS" {
        let _ = write_loopback_preflight(stream, allowed_origin);
        return None;
    }
    if request.method != "POST" || request.path != "/complete" {
        let _ = write_loopback_response(stream, 404, allowed_origin, "{\"error\":\"not_found\"}");
        return None;
    }
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&request.body) else {
        let _ = write_loopback_response(stream, 400, allowed_origin, "{\"error\":\"json\"}");
        return None;
    };
    if payload.get("nonce").and_then(serde_json::Value::as_str) != Some(expected_nonce) {
        let _ = write_loopback_response(stream, 403, allowed_origin, "{\"error\":\"nonce\"}");
        return None;
    }
    if payload
        .get("cancelled")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        let _ = write_loopback_response(stream, 200, allowed_origin, "{\"ok\":true}");
        return Some(serde_json::json!({"__cancelled": true}));
    }
    let Some(credential) = payload.get("credential").cloned() else {
        let _ = write_loopback_response(stream, 400, allowed_origin, "{\"error\":\"credential\"}");
        return None;
    };
    let _ = write_loopback_response(stream, 200, allowed_origin, "{\"ok\":true}");
    Some(credential)
}

#[cfg(not(target_os = "windows"))]
fn write_loopback_preflight(stream: &mut TcpStream, origin: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Methods: POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Allow-Private-Network: true\r\nVary: Origin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

#[cfg(not(target_os = "windows"))]
fn write_loopback_response(
    stream: &mut TcpStream,
    status: u16,
    origin: &str,
    body: &str,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Error",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nAccess-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Methods: POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Allow-Private-Network: true\r\nVary: Origin\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[cfg(all(test, not(target_os = "windows")))]
mod browser_webauthn_bridge_tests {
    use super::*;
    use std::net::TcpListener;

    fn connected_stream() -> TcpStream {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind test listener");
        let address = listener.local_addr().expect("test listener address");
        let client = TcpStream::connect(address).expect("connect test client");
        let (server, _) = listener.accept().expect("accept test client");
        drop(client);
        server
    }

    #[test]
    fn loopback_bridge_accepts_only_matching_origin_and_one_time_nonce() {
        let mut stream = connected_stream();
        let credential = serde_json::json!({"id":"credential-id","type":"public-key"});
        let request = LoopbackRequest {
            method: "POST".to_owned(),
            path: "/complete".to_owned(),
            origin: Some("https://accounts.example.com".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "nonce": "single-use-nonce",
                "credential": credential.clone()
            }))
            .expect("serialize callback"),
        };

        let result = handle_loopback_request(
            &mut stream,
            request,
            "https://accounts.example.com",
            "single-use-nonce",
        );

        assert_eq!(result, Some(credential));
    }

    #[test]
    fn loopback_bridge_returns_a_cancelled_result_to_the_launcher() {
        let mut stream = connected_stream();
        let request = LoopbackRequest {
            method: "POST".to_owned(),
            path: "/complete".to_owned(),
            origin: Some("https://accounts.example.com".to_owned()),
            body: br#"{"nonce":"single-use-nonce","cancelled":true}"#.to_vec(),
        };

        let result = handle_loopback_request(
            &mut stream,
            request,
            "https://accounts.example.com",
            "single-use-nonce",
        );

        assert_eq!(result, Some(serde_json::json!({"__cancelled": true})));
    }

    #[test]
    fn loopback_bridge_rejects_wrong_origin_or_nonce() {
        let mut stream = connected_stream();
        let request = LoopbackRequest {
            method: "POST".to_owned(),
            path: "/complete".to_owned(),
            origin: Some("https://attacker.example".to_owned()),
            body: br#"{"nonce":"wrong","credential":{"id":"credential-id"}}"#.to_vec(),
        };

        let result = handle_loopback_request(
            &mut stream,
            request,
            "https://accounts.example.com",
            "single-use-nonce",
        );

        assert!(result.is_none());
    }
}
