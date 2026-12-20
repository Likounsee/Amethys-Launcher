//! Persistent account-session storage backed by the operating system credential vault.
//!
//! Only the rotating refresh token, its stable retry ID, and account email are stored. Access tokens,
//! MFA proofs, passwords and provisioning secrets are never persisted here.
use keyring::{Entry, Error as KeyringError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

const SERVICE: &str = "com.amethys.launcher.account";
const USER: &str = "primary-session";
// Server tokens are "am_rt_" followed by 32 random bytes encoded as
// unpadded base64url (43 characters). Keep the vault parser in lockstep.
const REFRESH_TOKEN_LEN: usize = "am_rt_".len() + 43;

#[derive(Serialize, Deserialize)]
pub struct StoredAccountSession {
    pub email: String,
    pub refresh_token: Zeroizing<String>,
    #[serde(default = "Uuid::new_v4")]
    pub refresh_request_id: Uuid,
}

fn valid_refresh_token(token: &str) -> bool {
    token.len() == REFRESH_TOKEN_LEN
        && token.starts_with("am_rt_")
        && token[6..]
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn entry() -> Result<Entry, String> {
    Entry::new(SERVICE, USER)
        .map_err(|_| crate::locale::t("vault.le_coffre_fort_securise_du_systeme"))
}

fn optional_entry() -> Result<Option<Entry>, String> {
    match Entry::new(SERVICE, USER) {
        Ok(entry) => Ok(Some(entry)),
        Err(KeyringError::NoDefaultStore | KeyringError::NotSupportedByStore(_)) => Ok(None),
        Err(_) => Err(crate::locale::t(
            "vault.le_coffre_fort_securise_du_systeme_2",
        )),
    }
}

fn validate_session_input<'a>(email: &'a str, refresh_token: &str) -> Result<&'a str, String> {
    let email = email.trim();
    if email.is_empty() || email.len() > 254 || email.chars().any(char::is_control) {
        return Err(crate::locale::t("vault.l_adresse_e_mail_du_compte"));
    }
    if !valid_refresh_token(refresh_token) {
        return Err(crate::locale::t("vault.le_jeton_de_session_a_enregistrer"));
    }
    Ok(email)
}

pub fn save(email: &str, refresh_token: &str, refresh_request_id: Uuid) -> Result<(), String> {
    if refresh_request_id.is_nil() {
        return Err(crate::locale::t(
            "account_api.l_identifiant_de_renouvellement_est_invalide",
        ));
    }
    let email = validate_session_input(email, refresh_token)?;

    let stored = StoredAccountSession {
        email: email.to_owned(),
        refresh_token: Zeroizing::new(refresh_token.to_owned()),
        refresh_request_id,
    };
    let serialized = Zeroizing::new(
        serde_json::to_string(&stored)
            .map_err(|_| crate::locale::t("vault.impossible_de_preparer_la_session_securisee"))?,
    );
    entry()?
        .set_password(&serialized)
        .map_err(|_| crate::locale::t("vault.impossible_d_enregistrer_la_session_dans"))
}

pub fn load() -> Result<Option<StoredAccountSession>, String> {
    let Some(entry) = optional_entry()? else {
        return Ok(None);
    };
    let serialized = match entry.get_password() {
        Ok(value) => Zeroizing::new(value),
        Err(KeyringError::NoEntry) => return Ok(None),
        Err(_) => {
            return Err(crate::locale::t("vault.impossible_de_lire_le_coffre_fort"));
        }
    };
    let stored: StoredAccountSession = serde_json::from_str(&serialized)
        .map_err(|_| crate::locale::t("vault.la_session_enregistree_dans_le_coffre"))?;
    if stored.email.trim().is_empty()
        || stored.email.len() > 254
        || stored.email.chars().any(char::is_control)
        || !valid_refresh_token(&stored.refresh_token)
        || stored.refresh_request_id.is_nil()
    {
        return Err(crate::locale::t(
            "vault.la_session_enregistree_dans_le_coffre",
        ));
    }
    Ok(Some(stored))
}

/// Replace the remembered account session without leaving an older credential
/// behind if the operating-system vault rejects the new value.
pub fn replace_session(
    email: &str,
    refresh_token: &str,
    refresh_request_id: Uuid,
) -> Result<(), String> {
    // Reject malformed replacement data before touching the existing credential.
    validate_session_input(email, refresh_token)?;
    if refresh_request_id.is_nil() {
        return Err(crate::locale::t(
            "account_api.l_identifiant_de_renouvellement_est_invalide",
        ));
    }
    match save(email, refresh_token, refresh_request_id) {
        Ok(()) => Ok(()),
        Err(save_error) => match delete() {
            Ok(()) => Err(save_error),
            Err(cleanup_error) => Err(crate::locale::tf(
                "vault.l_ancien_jeton_de_renouvellement_n",
                &[
                    ("save_error", &(save_error).to_string()),
                    ("cleanup_error", &(cleanup_error).to_string()),
                ],
            )),
        },
    }
}

/// Persist a rotated refresh credential without deleting the old retry material
/// when the OS vault reports a write failure. The old token + request ID can
/// still recover the committed server response during the receipt retention window.
pub fn replace_after_refresh(
    email: &str,
    refresh_token: &str,
    refresh_request_id: Uuid,
) -> Result<(), String> {
    validate_session_input(email, refresh_token)?;
    if refresh_request_id.is_nil() {
        return Err(crate::locale::t(
            "account_api.l_identifiant_de_renouvellement_est_invalide",
        ));
    }
    save(email, refresh_token, refresh_request_id)
}

pub fn delete() -> Result<(), String> {
    let Some(entry) = optional_entry()? else {
        return Ok(());
    };
    match entry.delete_credential() {
        Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
        Err(_) => Err(crate::locale::t("vault.impossible_d_effacer_la_session_du")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_vault_entries_receive_a_refresh_request_id() {
        let refresh_token = format!("am_rt_{}", "A".repeat(43));
        let serialized = serde_json::json!({
            "email": "legacy@example.test",
            "refresh_token": refresh_token,
        })
        .to_string();
        let stored: StoredAccountSession =
            serde_json::from_str(&serialized).expect("legacy vault entry remains readable");
        assert!(!stored.refresh_request_id.is_nil());
    }

    #[test]
    fn stored_session_validation_rejects_non_refresh_tokens() {
        assert!(save(
            "user@example.test",
            "am_at_not-a-refresh-token",
            Uuid::new_v4()
        )
        .is_err());
        assert!(save("user@example.test", "", Uuid::new_v4()).is_err());
        assert!(save(
            "bad\nemail@example.test",
            "am_rt_0123456789",
            Uuid::new_v4()
        )
        .is_err());
        assert!(!valid_refresh_token("am_rt_"));
        assert!(!valid_refresh_token("am_at_0123456789"));
        assert!(!valid_refresh_token("am_rt_0123456789"));
        assert!(!valid_refresh_token(&format!("am_rt_{}", "a".repeat(44))));
        assert!(!valid_refresh_token(&format!("am_rt_{}!", "a".repeat(42))));
        assert!(valid_refresh_token(&format!("am_rt_{}", "A".repeat(43))));
        assert!(valid_refresh_token(&format!(
            "am_rt_{}",
            "_-".repeat(21) + "_"
        )));
    }
}
