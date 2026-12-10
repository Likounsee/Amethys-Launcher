mod config;

use std::{error::Error, net::SocketAddr, sync::Arc, time::Duration};

use amethys_account_server::{
    http::{AppState, router},
    profile_assets::ProfileAssetStore,
};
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
    let mail_outbox_keyring = config.mail_outbox_keyring;
    let account_mailer = config.account_mailer;
    if config.mfa_totp_keyring.is_some() || mail_outbox_keyring.is_some() {
        tokio::spawn(amethys_account_server::key_rotation::run_worker(
            database.clone(),
            config.mfa_totp_keyring.clone(),
            mail_outbox_keyring.clone(),
        ));
    }
    if let (Some(keyring), Some(mailer)) = (&mail_outbox_keyring, &account_mailer) {
        let worker_keyring = Arc::clone(keyring);
        let worker_mailer: Arc<dyn amethys_account_server::mailer::AccountMailDelivery> =
            mailer.clone();
        tokio::spawn(amethys_account_server::mail_outbox::run_worker(
            database.clone(),
            worker_keyring,
            worker_mailer,
        ));
    }
    let app = router(
        AppState::new(database, config.mfa_totp_keyring)
            .with_password_login_limiter(
                login_rate_limit_keyring,
                config.login_email_limit,
                config.login_ip_limit,
            )
            .with_mail_outbox_keyring(mail_outbox_keyring)
            .with_account_mailer(account_mailer)
            .with_webauthn(config.webauthn)
            .with_profile_asset_store(ProfileAssetStore::new(config.profile_asset_dir)),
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
    #[cfg(unix)]
    {
        let mut terminate =
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(signal) => signal,
                Err(error) => {
                    warn!(error = %error, "failed to install SIGTERM handler; waiting for Ctrl-C");
                    if let Err(error) = tokio::signal::ctrl_c().await {
                        warn!(error = %error, "failed to listen for Ctrl-C; shutting down");
                    }
                    return;
                }
            };

        tokio::select! {
            result = tokio::signal::ctrl_c() => {
                if let Err(error) = result {
                    warn!(error = %error, "failed to listen for Ctrl-C; shutting down");
                }
            }
            _ = terminate.recv() => {
                info!("received SIGTERM; shutting down gracefully");
            }
        }
    }

    #[cfg(not(unix))]
    if let Err(error) = tokio::signal::ctrl_c().await {
        warn!(error = %error, "failed to listen for Ctrl-C; shutting down");
    }
}
