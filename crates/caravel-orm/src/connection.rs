use std::time::Duration;

use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbErr};

/// Connect to SQLite (`sqlite://path?mode=rwc` or `sqlite::memory:`).
///
/// File databases are switched to WAL. In-memory databases are limited to a
/// single pooled connection, because each connection would otherwise see its
/// own empty database.
pub async fn connect(url: &str) -> Result<DatabaseConnection, DbErr> {
    let in_memory = url.contains(":memory:") || url.contains("mode=memory");
    let mut opts = ConnectOptions::new(url.to_owned());
    opts.sqlx_logging(false).connect_timeout(Duration::from_secs(5));
    if in_memory {
        opts.max_connections(1).min_connections(1);
    }
    let db = Database::connect(opts).await?;
    if !in_memory {
        db.execute_unprepared("PRAGMA journal_mode = WAL").await?;
    }
    Ok(db)
}
