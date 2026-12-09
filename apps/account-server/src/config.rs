use std::{
    fmt, io::Read, net::SocketAddr, num::NonZeroU32, path::PathBuf, sync::Arc, time::Duration,
};

use amethys_account_server::{
    auth::login_rate_limit::LoginRateLimitKeyRing,
    mailer::AccountMailer,
    mfa::secret::{TotpKeyRing, TotpSecretKey},
};
use data_encoding::BASE64;
use serde::Deserialize;
use thiserror::Error;
use url::Url;
use webauthn_rs::prelude::{Webauthn, WebauthnBuilder};
use zeroize::{Zeroize, Zeroizing};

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
    pub profile_asset_dir: PathBuf,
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
    #[error("ACCOUNT_KEY_PROVIDER or Vault Transit configuration is invalid")]
    InvalidKeyProvider,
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
        let key_provider = load_key_material_provider()?;
        config.mfa_totp_keyring = load_totp_keyring(&key_provider)?;
        config.mail_outbox_keyring = load_mail_outbox_keyring(&key_provider)?;
        config.account_mailer = load_account_mailer()?;
        config.webauthn = load_webauthn()?;
        config.profile_asset_dir = std::env::var_os("ACCOUNT_PROFILE_ASSET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("./data/profile-assets"));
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
            profile_asset_dir: PathBuf::from("./data/profile-assets"),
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

enum KeyMaterialProvider {
    Environment,
    VaultTransit(VaultTransitUnwrapper),
}

impl KeyMaterialProvider {
    fn decode_key(&self, encoded: &str) -> Result<Zeroizing<[u8; 32]>, ConfigError> {
        match self {
            Self::Environment => Ok(Zeroizing::new(decode_hex_key(encoded)?)),
            Self::VaultTransit(vault) => vault.unwrap_key(encoded),
        }
    }
}

struct VaultTransitUnwrapper {
    address: String,
    transit_key: String,
    token: Zeroizing<String>,
    namespace: Option<String>,
    agent: ureq::Agent,
}

#[derive(Deserialize)]
struct VaultDecryptResponse {
    data: VaultDecryptData,
}

#[derive(Deserialize)]
struct VaultDecryptData {
    plaintext: String,
}

impl Drop for VaultDecryptData {
    fn drop(&mut self) {
        self.plaintext.zeroize();
    }
}

impl VaultTransitUnwrapper {
    fn from_env() -> Result<Self, ConfigError> {
        let address = std::env::var("VAULT_ADDR").map_err(|_| ConfigError::InvalidKeyProvider)?;
        let token = Zeroizing::new(
            std::env::var("VAULT_TOKEN").map_err(|_| ConfigError::InvalidKeyProvider)?,
        );
        let transit_key =
            std::env::var("VAULT_TRANSIT_KEY").map_err(|_| ConfigError::InvalidKeyProvider)?;
        let namespace = match std::env::var("VAULT_NAMESPACE") {
            Ok(value) if !value.is_empty() => Some(value),
            Ok(_) | Err(std::env::VarError::NotPresent) => None,
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(ConfigError::InvalidKeyProvider);
            }
        };
        let address = validate_vault_address(&address)?;
        if token.is_empty()
            || token.len() > 8192
            || token.chars().any(char::is_control)
            || transit_key.is_empty()
            || transit_key.len() > 128
            || !transit_key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
            || namespace
                .as_ref()
                .is_some_and(|value| value.len() > 256 || value.chars().any(char::is_control))
        {
            return Err(ConfigError::InvalidKeyProvider);
        }

        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(8))
            .timeout_connect(Duration::from_secs(3))
            .timeout_read(Duration::from_secs(5))
            .timeout_write(Duration::from_secs(5))
            .redirects(0)
            .build();

        Ok(Self {
            address,
            transit_key,
            token,
            namespace,
            agent,
        })
    }

    fn unwrap_key(&self, ciphertext: &str) -> Result<Zeroizing<[u8; 32]>, ConfigError> {
        if ciphertext.len() > 4096
            || !ciphertext.starts_with("vault:v")
            || ciphertext.chars().any(char::is_whitespace)
        {
            return Err(ConfigError::InvalidKeyProvider);
        }
        let url = format!("{}/v1/transit/decrypt/{}", self.address, self.transit_key);
        let payload = serde_json::json!({ "ciphertext": ciphertext }).to_string();
        let mut request = self
            .agent
            .post(&url)
            .set("X-Vault-Token", self.token.as_str())
            .set("Content-Type", "application/json");
        if let Some(namespace) = &self.namespace {
            request = request.set("X-Vault-Namespace", namespace);
        }
        let response = request
            .send_string(&payload)
            .map_err(|_| ConfigError::InvalidKeyProvider)?;
        let mut body = Zeroizing::new(Vec::new());
        response
            .into_reader()
            .take(16 * 1024)
            .read_to_end(&mut body)
            .map_err(|_| ConfigError::InvalidKeyProvider)?;
        let decoded: VaultDecryptResponse =
            serde_json::from_slice(&body).map_err(|_| ConfigError::InvalidKeyProvider)?;
        let plaintext = Zeroizing::new(
            BASE64
                .decode(decoded.data.plaintext.as_bytes())
                .map_err(|_| ConfigError::InvalidKeyProvider)?,
        );
        let mut key = Zeroizing::new([0_u8; 32]);
        key.copy_from_slice(plaintext.as_slice());
        Ok(key)
    }
}

fn validate_vault_address(value: &str) -> Result<String, ConfigError> {
    let url = Url::parse(value).map_err(|_| ConfigError::InvalidKeyProvider)?;
    let host = url.host_str().ok_or(ConfigError::InvalidKeyProvider)?;
    let is_loopback = matches!(host, "localhost" | "127.0.0.1" | "::1");
    if (url.scheme() != "https" && !(url.scheme() == "http" && is_loopback))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(ConfigError::InvalidKeyProvider);
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

fn load_key_material_provider() -> Result<KeyMaterialProvider, ConfigError> {
    match std::env::var("ACCOUNT_KEY_PROVIDER") {
        Ok(value) if value == "environment" => Ok(KeyMaterialProvider::Environment),
        Ok(value) if value == "vault-transit" => Ok(KeyMaterialProvider::VaultTransit(
            VaultTransitUnwrapper::from_env()?,
        )),
        Ok(_) => Err(ConfigError::InvalidKeyProvider),
        Err(std::env::VarError::NotPresent) => Ok(KeyMaterialProvider::Environment),
        Err(std::env::VarError::NotUnicode(_)) => Err(ConfigError::InvalidKeyProvider),
    }
}

fn load_mail_outbox_keyring(
    provider: &KeyMaterialProvider,
) -> Result<Option<Arc<TotpKeyRing>>, ConfigError> {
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
    let keyring = parse_totp_keyring_with_provider(&active_version, &encoded_keys, provider)
        .map_err(|_| ConfigError::InvalidMailOutboxKeyring)?;
    Ok(Some(Arc::new(keyring)))
}

fn load_totp_keyring(
    provider: &KeyMaterialProvider,
) -> Result<Option<Arc<TotpKeyRing>>, ConfigError> {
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
    let keyring = parse_totp_keyring_with_provider(&active_version, &encoded_keys, provider)?;
    Ok(Some(Arc::new(keyring)))
}

/// Parse environment-hex entries for unit tests. Production startup always
/// supplies the configured key-material provider explicitly.
#[cfg(test)]
fn parse_totp_keyring(
    active_version: &str,
    encoded_keys: &str,
) -> Result<TotpKeyRing, ConfigError> {
    parse_totp_keyring_with_provider(
        active_version,
        encoded_keys,
        &KeyMaterialProvider::Environment,
    )
}

fn parse_totp_keyring_with_provider(
    active_version: &str,
    encoded_keys: &str,
    provider: &KeyMaterialProvider,
) -> Result<TotpKeyRing, ConfigError> {
    let mut keys = Vec::new();
    for entry in encoded_keys.split(';') {
        let (version, encoded_key) = entry
            .split_once('=')
            .ok_or(ConfigError::InvalidTotpKeyring)?;
        let key = provider.decode_key(encoded_key)?;
        keys.push(TotpSecretKey::new(version, *key));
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
        BASE64, Config, ConfigError, VaultTransitUnwrapper, decode_hex_key,
        parse_login_rate_limit_keyring, parse_totp_keyring, validate_vault_address,
    };
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };
    use zeroize::Zeroizing;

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
    fn vault_transit_requires_tls_outside_loopback_and_rejects_url_credentials() {
        assert_eq!(
            validate_vault_address("https://vault.example.com").expect("HTTPS Vault URL"),
            "https://vault.example.com"
        );
        assert_eq!(
            validate_vault_address("http://127.0.0.1:8200").expect("loopback development Vault"),
            "http://127.0.0.1:8200"
        );
        assert!(validate_vault_address("http://vault.example.com").is_err());
        assert!(validate_vault_address("https://user:pass@vault.example.com").is_err());
        assert!(validate_vault_address("https://vault.example.com/v1").is_err());
    }

    #[test]
    fn vault_transit_unwraps_a_32_byte_key_over_authenticated_http() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock Vault");
        let address = listener.local_addr().expect("read mock Vault address");
        let encoded_key = BASE64.encode(&[0x5a; 32]);
        let response_body = serde_json::json!({
            "data": { "plaintext": encoded_key }
        })
        .to_string();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept mock Vault request");
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("set mock Vault read timeout");
            let mut request = Vec::new();
            let mut chunk = [0_u8; 1024];
            loop {
                let read = stream.read(&mut chunk).expect("read Vault request");
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
                let Some(header_end) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let headers = String::from_utf8_lossy(&request[..header_end]);
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .expect("content length header");
                if request.len() >= header_end + 4 + content_length {
                    let headers = headers.to_ascii_lowercase();
                    assert!(headers.contains("x-vault-token: unit-token"));
                    assert!(headers.contains("x-vault-namespace: unit"));
                    let request_line = String::from_utf8_lossy(&request[..header_end]);
                    assert!(
                        request_line
                            .starts_with("POST /v1/transit/decrypt/amethys-account HTTP/1.1")
                    );
                    let payload: serde_json::Value = serde_json::from_slice(
                        &request[header_end + 4..header_end + 4 + content_length],
                    )
                    .expect("Vault decrypt request JSON");
                    assert_eq!(payload["ciphertext"], "vault:v1:opaque-ciphertext");
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            stream
                .write_all(response.as_bytes())
                .expect("write mock Vault response");
        });

        let provider = VaultTransitUnwrapper {
            address: format!("http://{address}"),
            transit_key: "amethys-account".to_owned(),
            token: Zeroizing::new("unit-token".to_owned()),
            namespace: Some("unit".to_owned()),
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(5))
                .timeout_connect(Duration::from_secs(2))
                .timeout_read(Duration::from_secs(2))
                .timeout_write(Duration::from_secs(2))
                .redirects(0)
                .build(),
        };
        let key = provider
            .unwrap_key("vault:v1:opaque-ciphertext")
            .expect("unwrap the test DEK");
        assert_eq!(*key, [0x5a; 32]);
        server.join().expect("mock Vault server thread");
        assert!(provider.unwrap_key("not-vault-ciphertext").is_err());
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
