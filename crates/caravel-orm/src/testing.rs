//! Throwaway databases for test suites, on either backend.
//!
//! ```ignore
//! let t = caravel_orm::testing::TestDatabase::new().await;
//! Migrator::up(&t.db, None).await?;
//! ```
//!
//! By default each test gets its own SQLite file in the system temp directory. If the environment
//! variable `CARAVEL_TEST_DATABASE_URL` holds a PostgreSQL URL (with rights to `CREATE DATABASE`),
//! each test instead gets a fresh, uniquely named database on that server. Either way the database is
//! removed when the value is dropped, so tests never share state and can run in parallel.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sea_orm::{ConnectionTrait, Database, DatabaseConnection};

pub const ENV_VAR: &str = "CARAVEL_TEST_DATABASE_URL";

enum Cleanup {
    SqliteFile(PathBuf),
    Postgres { admin_url: String, name: String },
}

pub struct TestDatabase {
    pub db: DatabaseConnection,
    /// URL of this test's own database (usable by CLI-level tests).
    pub url: String,
    cleanup: Option<Cleanup>,
}

fn unique_name() -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!(
        "caravel_test_{}_{}_{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed),
        nanos % 1_000_000_000
    )
}

impl TestDatabase {
    /// SQLite unless `CARAVEL_TEST_DATABASE_URL` is set.
    pub async fn new() -> Self {
        match std::env::var(ENV_VAR) {
            Ok(url) if !url.is_empty() => Self::postgres(&url).await,
            _ => Self::sqlite().await,
        }
    }

    pub fn is_postgres(&self) -> bool {
        matches!(self.cleanup, Some(Cleanup::Postgres { .. }))
    }

    /// `true` when the environment selects PostgreSQL for this run.
    pub fn postgres_configured() -> bool {
        std::env::var(ENV_VAR).is_ok_and(|v| !v.is_empty())
    }

    pub async fn sqlite() -> Self {
        let path = std::env::temp_dir().join(format!("{}.sqlite3", unique_name()));
        let url = format!("sqlite://{}?mode=rwc", path.display());
        let db = crate::connect(&url).await.expect("create SQLite test database");
        Self { db, url, cleanup: Some(Cleanup::SqliteFile(path)) }
    }

    pub async fn postgres(admin_url: &str) -> Self {
        let name = unique_name();
        let admin = Database::connect(admin_url).await.expect("connect to PostgreSQL admin database");
        admin
            .execute_unprepared(&format!("CREATE DATABASE \"{name}\""))
            .await
            .expect("CREATE DATABASE (does the test role have CREATEDB?)");
        let url = replace_database(admin_url, &name);
        let db = crate::connect(&url).await.expect("connect to PostgreSQL test database");
        Self { db, url, cleanup: Some(Cleanup::Postgres { admin_url: admin_url.to_owned(), name }) }
    }
}

/// `postgres://u:p@host:port/db?opts` with the database name swapped.
fn replace_database(url: &str, name: &str) -> String {
    let (base, query) = url.split_once('?').map_or((url, None), |(b, q)| (b, Some(q)));
    let scheme_end = base.find("://").map_or(0, |i| i + 3);
    let path_start = base[scheme_end..].find('/').map_or(base.len(), |i| scheme_end + i);
    let mut out = format!("{}/{name}", &base[..path_start]);
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    out
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        match self.cleanup.take() {
            Some(Cleanup::SqliteFile(path)) => {
                for suffix in ["", "-wal", "-shm"] {
                    let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
                }
            }
            Some(Cleanup::Postgres { admin_url, name }) => {
                // Drop is synchronous, and a `#[tokio::test]` runtime may be blocked here, so do the work on a
                // separate thread with its own runtime. It must NOT touch this test's connection pool (whose
                // background tasks live on the blocked runtime, which would deadlock): `FORCE` makes the server
                // terminate those connections instead. Best effort.
                let _ = std::thread::spawn(move || {
                    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
                        return;
                    };
                    rt.block_on(async {
                        if let Ok(admin) = Database::connect(&admin_url).await {
                            let _ = admin
                                .execute_unprepared(&format!(
                                    "DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"
                                ))
                                .await;
                        }
                    });
                })
                .join();
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::replace_database;

    #[test]
    fn swaps_only_the_database_name() {
        assert_eq!(replace_database("postgres://u:p@h:5432/admin", "t1"), "postgres://u:p@h:5432/t1");
        assert_eq!(
            replace_database("postgres://u:p@h/admin?sslmode=disable", "t1"),
            "postgres://u:p@h/t1?sslmode=disable"
        );
        assert_eq!(replace_database("postgres://u@h:5432", "t1"), "postgres://u@h:5432/t1");
    }
}
