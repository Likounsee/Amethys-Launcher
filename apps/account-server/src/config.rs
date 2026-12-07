use std::{net::SocketAddr, num::NonZeroU32};

use thiserror::Error;

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub bind_addr: SocketAddr,
    pub max_connections: NonZeroU32,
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
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        let database_url =
            std::env::var("DATABASE_URL").map_err(|_| ConfigError::MissingDatabaseUrl)?;
        let bind_addr = std::env::var("ACCOUNT_SERVER_BIND")
            .unwrap_or_else(|_| "127.0.0.1:8081".to_owned());
        let max_connections = std::env::var("ACCOUNT_DATABASE_MAX_CONNECTIONS")
            .unwrap_or_else(|_| "10".to_owned());

        Self::from_values(&database_url, &bind_addr, &max_connections)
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
            database_url: database_url.to_owned(),
            bind_addr,
            max_connections,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, ConfigError};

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
