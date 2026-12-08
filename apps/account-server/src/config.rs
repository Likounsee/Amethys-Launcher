use std::{fmt, net::SocketAddr, num::NonZeroU32, sync::Arc};

use amethys_account_server::{
    auth::login_rate_limit::LoginRateLimitKeyRing,
    mailer::AccountMailer,
    mfa::secret::{TotpKeyRing, TotpSecretKey},
};
use thiserror::Error;
use url::Url;
use webauthn_rs::prelude::{Webauthn, WebauthnBuilder};
use zeroize::Zeroizing;

pub struct Config {
    pub database_url: Zeroizing<String>,
    pub bind_addr: SocketAddr,
    pub max_connections: NonZeroU32,
    pub mfa_totp_keyring: Option<Arc<TotpKeyRing>>,
    pub mail_outbox_keyring: Option<Arc<TotpKeyRing>>,
    pub account_mailer: Option<Arc<AccountMailer>>,
    pub login_rate_limit_keyring: Option<Arc<LoginRateLimitKeyRing>>,
    pub login_email_limit: u32,
    pub login_ip_limit: u32,
    pub webauthn: Option<Arc<Webauthn>>,
}

impl fmt::Debug for Config {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Config")
            .field("database_url", &"[REDACTED]")
            .field("bind_addr", &self.bind_addr)
            .field("max_connections", &self.max_connections)
            .field("account_mailer_configured", &self.account_mailer.is_some())
            .field(
                "mail_outbox_keyring",
                &self
                    .mail_outbox_keyring
                    .as_ref()
                    .map(|ring| ring.active_version()),
            )
            .field(
                "mfa_totp_keyring",
                &self
                    .mfa_totp_keyring
                    .as_ref()
                    .map(|ring| ring.active_version()),
            )
            .finish()
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("DATABASE_URL is required")]
    MissingDatabaseUrl,
    #[error("DATABASE_URL cannot be empty")]
    EmptyDatabaseUrl,
    #[error("ACCOUNT_SERVER_BIND must be a valid socket address: {0}")]
    InvalidBindAddress(String),
    #[error("ACCOUNT_DATABASE_MAX_CONNECTIONS must be a positive integer")]
    InvalidMaxConnections,
    #[error("MFA_TOTP_KEYS or MFA_TOTP_ACTIVE_KEY_VERSION is invalid or incomplete")]
    InvalidTotpKeyring,
    #[error(
        "ACCOUNT_MAIL_ENCRYPTION_KEYS or ACCOUNT_MAIL_ENCRYPTION_ACTIVE_KEY_VERSION is invalid or incomplete"
    )]
    InvalidMailOutboxKeyring,
    #[error("ACCOUNT_SMTP_* and ACCOUNT_PUBLIC_BASE_URL configuration is invalid or incomplete")]
    InvalidAccountMailer,
    #[error(
        "ACCOUNT_LOGIN_RATE_LIMIT_KEYS or ACCOUNT_LOGIN_RATE_LIMIT_ACTIVE_KEY_ID is invalid or missing"
    )]
    InvalidLoginRateLimitKeyring,
    #[error(
        "ACCOUNT_LOGIN_EMAIL_LIMIT must be positive and ACCOUNT_LOGIN_IP_LIMIT must be non-negative"
    )]
    InvalidLoginRateLimitLimits,
    #[error(
        "WEBAUTHN_RP_ID, WEBAUTHN_RP_ORIGIN and WEBAUTHN_RP_NAME must be valid and configured together"
    )]
    InvalidWebauthn,
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        let database_url = Zeroizing::new(
            std::env::var("DATABASE_URL").map_err(|_| ConfigError::MissingDatabaseUrl)?,
        );
        let bind_addr =
            std::env::var("ACCOUNT_SERVER_BIND").unwrap_or_else(|_| "127.0.0.1:8081".to_owned());
        let max_connections =
            std::env::var("ACCOUNT_DATABASE_MAX_CONNECTIONS").unwrap_or_else(|_| "10".to_owned());

        let mut config = Self::from_values(database_url.as_str(), &bind_addr, &max_connections)?;
        config.mfa_totp_keyring = load_totp_keyring()?;
        config.mail_outbox_keyring = load_mail_outbox_keyring()?;
        config.account_mailer = load_account_mailer()?;
        config.webauthn = load_webauthn()?;
        if config.account_mailer.is_some() && config.mail_outbox_keyring.is_none() {
            return Err(ConfigError::InvalidMailOutboxKeyring);
        }
        config.login_rate_limit_keyring = Some(Arc::new(load_login_rate_limit_keyring()?));
        config.login_email_limit = load_positive_limit("ACCOUNT_LOGIN_EMAIL_LIMIT", 8)?;
        config.login_ip_limit = load_non_negative_limit("ACCOUNT_LOGIN_IP_LIMIT", 60)?;
        Ok(config)
    }

    fn from_values(
        database_url: &str,
        bind_addr: &str,
        max_connections: &str,
    ) -> Result<Self, ConfigError> {
        if database_url.trim().is_empty() {
            return Err(ConfigError::EmptyDatabaseUrl);
        }

        let bind_addr = bind_addr
            .parse()
            .map_err(|_| ConfigError::InvalidBindAddress(bind_addr.to_owned()))?;
        let max_connections = max_connections
            .parse::<u32>()
            .ok()
            .and_then(NonZeroU32::new)
            .ok_or(ConfigError::InvalidMaxConnections)?;

        Ok(Self {
            database_url: Zeroizing::new(database_url.to_owned()),
            bind_addr,
            max_connections,
            mfa_totp_keyring: None,
            mail_outbox_keyring: None,
            account_mailer: None,
            login_rate_limit_keyring: None,
            login_email_limit: 8,
            login_ip_limit: 60,
            webauthn: None,
        })
    }
}

fn load_webauthn() -> Result<Option<Arc<Webauthn>>, ConfigError> {
    let names = ["WEBAUTHN_RP_ID", "WEBAUTHN_RP_ORIGIN", "WEBAUTHN_RP_NAME"];
    let present = names
        .iter()
        .filter(|name| std::env::var_os(name).is_some())
        .count();
    if present == 0 {
        return Ok(None);
    }
    if present != names.len() {
        return Err(ConfigError::InvalidWebauthn);
    }

    let rp_id = std::env::var(names[0]).map_err(|_| ConfigError::InvalidWebauthn)?;
    let origin_text = std::env::var(names[1]).map_err(|_| ConfigError::InvalidWebauthn)?;
    let rp_name = std::env::var(names[2]).map_err(|_| ConfigError::InvalidWebauthn)?;
    if rp_id.is_empty()
        || rp_name.trim().is_empty()
        || rp_name.chars().count() > 64
        || rp_name.chars().any(char::is_control)
    {
        return Err(ConfigError::InvalidWebauthn);
    }
    let origin = Url::parse(&origin_text).map_err(|_| ConfigError::InvalidWebauthn)?;
    if !origin.username().is_empty()
        || origin.password().is_some()
        || origin.query().is_some()
        || origin.fragment().is_some()
        || origin.path() != "/"
    {
        return Err(ConfigError::InvalidWebauthn);
    }
    let builder =
        WebauthnBuilder::new(&rp_id, &origin).map_err(|_| ConfigError::InvalidWebauthn)?;
    let webauthn = builder
        .rp_name(&rp_name)
        .build()
        .map_err(|_| ConfigError::InvalidWebauthn)?;
    Ok(Some(Arc::new(webauthn)))
}

fn load_account_mailer() -> Result<Option<Arc<AccountMailer>>, ConfigError> {
    let names = [
        "ACCOUNT_SMTP_HOST",
        "ACCOUNT_SMTP_PORT",
        "ACCOUNT_SMTP_USERNAME",
        "ACCOUNT_SMTP_PASSWORD",
        "ACCOUNT_SMTP_FROM",
        "ACCOUNT_PUBLIC_BASE_URL",
    ];
    let present = names
        .iter()
        .filter(|name| std::env::var_os(name).is_some())
        .count();
    if present == 0 {
        return Ok(None);
    }
    if present != names.len() {
        return Err(ConfigError::InvalidAccountMailer);
    }

    let host = std::env::var(names[0]).map_err(|_| ConfigError::InvalidAccountMailer)?;
    let port = std::env::var(names[1])
        .map_err(|_| ConfigError::InvalidAccountMailer)?
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or(ConfigError::InvalidAccountMailer)?;
    let username = std::env::var(names[2]).map_err(|_| ConfigError::InvalidAccountMailer)?;
    let password =
        Zeroizing::new(std::env::var(names[3]).map_err(|_| ConfigError::InvalidAccountMailer)?);
    let sender = std::env::var(names[4]).map_err(|_| ConfigError::InvalidAccountMailer)?;
    let public_base_url = std::env::var(names[5]).map_err(|_| ConfigError::InvalidAccountMailer)?;

    AccountMailer::from_values(
        &host,
        port,
        &username,
        password.as_str(),
        &sender,
        &public_base_url,
    )
    .map(Some)
    .map_err(|_| ConfigError::InvalidAccountMailer)
}

fn load_positive_limit(name: &str, default: u32) -> Result<u32, ConfigError> {
    match std::env::var(name) {
        Ok(value) => value
            .parse::<u32>()
            .ok()
            .filter(|value| *value > 0)
            .ok_or(ConfigError::InvalidLoginRateLimitLimits),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(std::env::VarError::NotUnicode(_)) => Err(ConfigError::InvalidLoginRateLimitLimits),
    }
}

/// A zero IP threshold disables the application-level peer-IP dimension.
/// This is required behind a reverse proxy unless trusted client-IP extraction
/// is explicitly implemented; ingress/WAF must then enforce per-client limits.
fn load_non_negative_limit(name: &str, default: u32) -> Result<u32, ConfigError> {
    match std::env::var(name) {
        Ok(value) => value
            .parse::<u32>()
            .map_err(|_| ConfigError::InvalidLoginRateLimitLimits),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(std::env::VarError::NotUnicode(_)) => Err(ConfigError::InvalidLoginRateLimitLimits),
    }
}

fn load_login_rate_limit_keyring() -> Result<LoginRateLimitKeyRing, ConfigError> {
    let encoded_keys = Zeroizing::new(
        std::env::var("ACCOUNT_LOGIN_RATE_LIMIT_KEYS")
            .map_err(|_| ConfigError::InvalidLoginRateLimitKeyring)?,
    );
    let active_key_id = std::env::var("ACCOUNT_LOGIN_RATE_LIMIT_ACTIVE_KEY_ID")
        .map_err(|_| ConfigError::InvalidLoginRateLimitKeyring)?;
    parse_login_rate_limit_keyring(&active_key_id, &encoded_keys)
}

fn parse_login_rate_limit_keyring(
    active_key_id: &str,
    encoded_keys: &str,
) -> Result<LoginRateLimitKeyRing, ConfigError> {
    let mut keys = Vec::new();
    for entry in encoded_keys.split(';') {
        let (key_id, encoded_key) = entry
            .split_once('=')
            .ok_or(ConfigError::InvalidLoginRateLimitKeyring)?;
        let key = decode_login_hmac_key(encoded_key)?;
        keys.push((key_id.to_owned(), key));
    }
    LoginRateLimitKeyRing::new(active_key_id, keys)
        .map_err(|_| ConfigError::InvalidLoginRateLimitKeyring)
}

fn decode_login_hmac_key(encoded: &str) -> Result<[u8; 32], ConfigError> {
    if encoded.len() != 64 || !encoded.is_ascii() {
        return Err(ConfigError::InvalidLoginRateLimitKeyring);
    }
    let mut key = [0_u8; 32];
    let (pairs, remainder) = encoded.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(ConfigError::InvalidLoginRateLimitKeyring);
    }
    for (index, pair) in pairs.iter().enumerate() {
        let high = hex_nibble(pair[0]).ok_or(ConfigError::InvalidLoginRateLimitKeyring)?;
        let low = hex_nibble(pair[1]).ok_or(ConfigError::InvalidLoginRateLimitKeyring)?;
        key[index] = (high << 4) | low;
    }
    Ok(key)
}

fn load_mail_outbox_keyring() -> Result<Option<Arc<TotpKeyRing>>, ConfigError> {
    let encoded_keys = match std::env::var("ACCOUNT_MAIL_ENCRYPTION_KEYS") {
        Ok(value) => Zeroizing::new(value),
        Err(std::env::VarError::NotPresent) => {
            return if std::env::var_os("ACCOUNT_MAIL_ENCRYPTION_ACTIVE_KEY_VERSION").is_some() {
                Err(ConfigError::InvalidMailOutboxKeyring)
            } else {
                Ok(None)
            };
        }
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(ConfigError::InvalidMailOutboxKeyring);
        }
    };
    let active_version = std::env::var("ACCOUNT_MAIL_ENCRYPTION_ACTIVE_KEY_VERSION")
        .map_err(|_| ConfigError::InvalidMailOutboxKeyring)?;
    let keyring = parse_totp_keyring(&active_version, &encoded_keys)
        .map_err(|_| ConfigError::InvalidMailOutboxKeyring)?;
    Ok(Some(Arc::new(keyring)))
}

fn load_totp_keyring() -> Result<Option<Arc<TotpKeyRing>>, ConfigError> {
    let encoded_keys = match std::env::var("MFA_TOTP_KEYS") {
        Ok(value) => Zeroizing::new(value),
        Err(std::env::VarError::NotPresent) => {
            return if std::env::var_os("MFA_TOTP_ACTIVE_KEY_VERSION").is_some() {
                Err(ConfigError::InvalidTotpKeyring)
            } else {
                Ok(None)
            };
        }
        Err(std::env::VarError::NotUnicode(_)) => return Err(ConfigError::InvalidTotpKeyring),
    };
    let active_version = std::env::var("MFA_TOTP_ACTIVE_KEY_VERSION")
        .map_err(|_| ConfigError::InvalidTotpKeyring)?;
    let keyring = parse_totp_keyring(&active_version, &encoded_keys)?;
    Ok(Some(Arc::new(keyring)))
}

/// Parse key entries in version=64-hex-characters format, separated by semicolons.
fn parse_totp_keyring(
    active_version: &str,
    encoded_keys: &str,
) -> Result<TotpKeyRing, ConfigError> {
    let mut keys = Vec::new();
    for entry in encoded_keys.split(';') {
        let (version, encoded_key) = entry
            .split_once('=')
            .ok_or(ConfigError::InvalidTotpKeyring)?;
        let key = decode_hex_key(encoded_key)?;
        keys.push(TotpSecretKey::new(version, key));
    }

    TotpKeyRing::new(active_version, keys).map_err(|_| ConfigError::InvalidTotpKeyring)
}

fn decode_hex_key(encoded: &str) -> Result<[u8; 32], ConfigError> {
    if encoded.len() != 64 || !encoded.is_ascii() {
        return Err(ConfigError::InvalidTotpKeyring);
    }

    let mut key = [0_u8; 32];
    let (pairs, remainder) = encoded.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(ConfigError::InvalidTotpKeyring);
    }

    for (index, pair) in pairs.iter().enumerate() {
        let high = hex_nibble(pair[0]).ok_or(ConfigError::InvalidTotpKeyring)?;
        let low = hex_nibble(pair[1]).ok_or(ConfigError::InvalidTotpKeyring)?;
        key[index] = (high << 4) | low;
    }
    Ok(key)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Config, ConfigError, decode_hex_key, parse_login_rate_limit_keyring, parse_totp_keyring,
    };

    #[test]
    fn parses_versioned_totp_key_ring_and_rejects_bad_material() {
        let key_v1 = "11".repeat(32);
        let key_v2 = "22".repeat(32);
        let ring = parse_totp_keyring("key-v2", &format!("key-v1={key_v1};key-v2={key_v2}"))
            .expect("valid key ring");
        assert_eq!(ring.active_version(), "key-v2");

        assert!(decode_hex_key("not-hex").is_err());
        assert!(parse_totp_keyring("missing", &format!("key-v1={key_v1}")).is_err());
        assert!(parse_totp_keyring("key-v1", &format!("key-v1={key_v1};key-v1={key_v2}")).is_err());
    }

    #[test]
    fn parses_overlapping_login_rate_limit_hmac_keys() {
        let old_key = "11".repeat(32);
        let new_key = "22".repeat(32);
        let ring =
            parse_login_rate_limit_keyring("key-v2", &format!("key-v1={old_key};key-v2={new_key}"))
                .expect("valid overlapping login rate-limit key ring");
        assert!(format!("{ring:?}").contains("key-v2"));
        assert!(!format!("{ring:?}").contains(&old_key));
        assert!(parse_login_rate_limit_keyring("missing", &format!("key-v1={old_key}")).is_err());
        assert!(parse_login_rate_limit_keyring("key-v1", "key-v1=bad").is_err());
    }

    #[test]
    fn parses_valid_configuration() {
        let config = Config::from_values(
            "postgres://amethys:secret@localhost/amethys",
            "127.0.0.1:8081",
            "12",
        )
        .expect("valid configuration");

        assert_eq!(config.bind_addr.to_string(), "127.0.0.1:8081");
        assert_eq!(config.max_connections.get(), 12);
    }

    #[test]
    fn debug_output_redacts_database_credentials() {
        let config = Config::from_values(
            "postgres://account:top-secret@localhost/amethys",
            "127.0.0.1:8081",
            "10",
        )
        .expect("valid configuration");

        let debug = format!("{config:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("top-secret"));
        assert!(!debug.contains("account:"));
    }

    #[test]
    fn rejects_empty_database_url() {
        let error = Config::from_values("", "127.0.0.1:8081", "10")
            .expect_err("empty database URL must fail");

        assert_eq!(error, ConfigError::EmptyDatabaseUrl);
    }

    #[test]
    fn rejects_invalid_bind_address() {
        let error = Config::from_values("postgres://localhost/amethys", "not-an-address", "10")
            .expect_err("invalid bind address must fail");

        assert!(matches!(error, ConfigError::InvalidBindAddress(_)));
    }

    #[test]
    fn rejects_zero_database_connections() {
        let error = Config::from_values("postgres://localhost/amethys", "127.0.0.1:8081", "0")
            .expect_err("zero connections must fail");

        assert_eq!(error, ConfigError::InvalidMaxConnections);
    }
}
