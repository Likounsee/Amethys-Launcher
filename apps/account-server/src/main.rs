mod config;

use std::{error::Error, net::SocketAddr, time::Duration};

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use config::Config;
use serde::Serialize;
use sqlx::{PgPool, postgres::PgPoolOptions};
use tokio::net::TcpListener;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

#[derive(Clone)]
struct AppState {
    database: PgPool,
    _mfa_totp_keyring: Option<std::sync::Arc<amethys_account_server::mfa::secret::TotpKeyRing>>,
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    service: &'static str,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    init_tracing();

    let config = Config::from_env()?;
    let database = PgPoolOptions::new()
        .max_connections(config.max_connections.get())
        .acquire_timeout(Duration::from_secs(5))
        .connect(config.database_url.as_str())
        .await?;

    let state = AppState {
        database,
        _mfa_totp_keyring: config.mfa_totp_keyring,
    };
    let app = Router::new()
        .route("/health/live", get(liveness))
        .route("/health/ready", get(readiness))
        .with_state(state);

    run_server(app, config.bind_addr).await
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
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

async fn run_server(
    app: Router,
    bind_addr: SocketAddr,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let listener = TcpListener::bind(bind_addr).await?;
    info!(address = %listener.local_addr()?, "Amethys account server listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        warn!(error = %error, "failed to listen for Ctrl-C; shutting down");
    }
}
