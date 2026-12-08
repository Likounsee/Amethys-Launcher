//! Multi-factor authentication primitives and account-domain services.

use std::time::{SystemTime, UNIX_EPOCH};

const MAX_RECENT_MFA_AUTHENTICATION_AGE_SECONDS: u64 = 5 * 60;

/// Accept only a recent MFA-authenticated timestamp from trusted session state.
pub(crate) fn has_recent_mfa_reauthentication(authenticated_at_unix: i64) -> bool {
    let Ok(authenticated_at) = u64::try_from(authenticated_at_unix) else {
        return false;
    };
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return false;
    };

    let now = now.as_secs();
    authenticated_at <= now && now - authenticated_at <= MAX_RECENT_MFA_AUTHENTICATION_AGE_SECONDS
}

pub mod enrollment;
pub mod onboarding;
pub mod provisioning;
pub mod recovery_codes;
pub mod repository;
pub mod revocation;
pub mod secret;
pub mod totp;
pub mod verification;
pub mod webauthn;
