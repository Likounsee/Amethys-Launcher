use std::{env, error::Error};

use sqlx::postgres::PgPoolOptions;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();

    let database_url = env::var("MIGRATOR_DATABASE_URL")
        .map_err(|_| "MIGRATOR_DATABASE_URL is required for schema migrations")?;

    let database = PgPoolOptions::new()
        .max_connections(1)
        .connect(&database_url)
        .await?;

    sqlx::migrate!("./migrations").run(&database).await?;
    info!("account database migrations completed");
    Ok(())
}
