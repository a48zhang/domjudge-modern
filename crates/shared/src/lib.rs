use sqlx::{postgres::PgPoolOptions, PgPool};
use std::time::Duration;

/// Shared by the modules assembled in one process.
pub async fn connect(url: &str, max_connections: u32) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect(url)
        .await
}

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");
pub mod cas_inventory;
pub mod cas_sweep;
