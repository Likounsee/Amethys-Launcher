mod config;

use std::{error::Error, net::SocketAddr, time::Duration};

use amethys_account_server::http::{AppState, router};
use config::Config;
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    init_tracing();

    let config = Config::from_env()?;
    let database = PgPoolOptions::new()
        .max_connections(config.max_connections.get())
        .acquire_timeout(Duration::from_secs(5))
        .connect(config.database_url.as_str())
        .await?;

    let login_rate_limit_keyring = config
        .login_rate_limit_keyring
        .ok_or("password-login HMAC key ring is required")?;
    let app = router(
        AppState::new(database, config.mfa_totp_keyring)
            .with_password_login_limiter(
                std::sync::Arc::new(login_rate_limit_keyring),
                config.login_email_limit,
                config.login_ip_limit,
            )
            .with_account_mailer(config.account_mailer),
    );
    run_server(app, config.bind_addr).await
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

async fn run_server(
    app: axum::Router,
    bind_addr: SocketAddr,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let listener = TcpListener::bind(bind_addr).await?;
    info!(address = %listener.local_addr()?, "Amethys account server listening");

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;

    Ok(())
}

async fn shutdown_signal() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        warn!(error = %error, "failed to listen for Ctrl-C; shutting down");
    }
}
