//! PostgreSQL schema migrations.
//!
//! Migrations live in the repository's `migrations/` directory and are applied
//! by SQLx in filename/version order. Keeping SQL out of Rust makes every
//! schema change reviewable, checksum-protected, and reproducible by local and
//! production tooling.

use sqlx::PgPool;

/// Compile-time checked, file-backed migrations.
pub static FILE_MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub async fn run_migrations(pool: &PgPool) -> Result<(), sqlx::Error> {
    FILE_MIGRATOR
        .run(pool)
        .await
        .map_err(|error| sqlx::Error::Migrate(Box::new(error)))
}
