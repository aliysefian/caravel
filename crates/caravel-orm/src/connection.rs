use std::time::Duration;

use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, DbErr};

/// Connect to SQLite (`sqlite://path?mode=rwc`, `sqlite::memory:`) or PostgreSQL
/// (`postgres://user:pass@host/db`). The backend is chosen from the URL scheme at run time.
///
/// SQLite file databases are switched to WAL. SQLite in-memory databases are limited to a single
/// pooled connection, because each connection would otherwise see its own empty database.
///
/// The pool size is SeaORM's default: **one connection for SQLite files** (all database access is serialized,
/// which limits throughput under concurrent load) and ten for PostgreSQL. Use [`connect_with_pool`] to change it.
pub async fn connect(url: &str) -> Result<DatabaseConnection, DbErr> {
    connect_with_pool(url, None).await
}

/// As [`connect`], with an explicit maximum pool size (`None` keeps the default described there). SQLite
/// in-memory databases always keep a single connection.
pub async fn connect_with_pool(url: &str, max_connections: Option<u32>) -> Result<DatabaseConnection, DbErr> {
    let in_memory = url.starts_with("sqlite:") && (url.contains(":memory:") || url.contains("mode=memory"));
    let mut opts = ConnectOptions::new(url.to_owned());
    opts.sqlx_logging(false).connect_timeout(Duration::from_secs(5));
    if in_memory {
        opts.max_connections(1).min_connections(1);
    } else if let Some(n) = max_connections {
        opts.max_connections(n.max(1));
    }
    let db = Database::connect(opts).await?;
    if db.get_database_backend() == DatabaseBackend::Sqlite && !in_memory {
        db.execute_unprepared("PRAGMA journal_mode = WAL").await?;
    }
    Ok(db)
}
