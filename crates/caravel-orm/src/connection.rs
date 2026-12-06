use std::time::Duration;

use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, DbErr};

/// Connect to SQLite (`sqlite://path?mode=rwc`, `sqlite::memory:`) or PostgreSQL
/// (`postgres://user:pass@host/db`). The backend is chosen from the URL scheme at run time.
///
/// SQLite file databases are switched to WAL. SQLite in-memory databases are limited to a single
/// pooled connection, because each connection would otherwise see its own empty database.
pub async fn connect(url: &str) -> Result<DatabaseConnection, DbErr> {
    let in_memory = url.starts_with("sqlite:") && (url.contains(":memory:") || url.contains("mode=memory"));
    let mut opts = ConnectOptions::new(url.to_owned());
    opts.sqlx_logging(false).connect_timeout(Duration::from_secs(5));
    if in_memory {
        opts.max_connections(1).min_connections(1);
    }
    let db = Database::connect(opts).await?;
    if db.get_database_backend() == DatabaseBackend::Sqlite && !in_memory {
        db.execute_unprepared("PRAGMA journal_mode = WAL").await?;
    }
    Ok(db)
}
