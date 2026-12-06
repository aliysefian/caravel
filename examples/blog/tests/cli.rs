//! Command-runner behaviour (`migrate`, `runserver` policy) through the library API.

use std::process::ExitCode;

use blog::Blog;
use caravel_cli::run_with;
use sea_orm::{ConnectionTrait, DbBackend, Statement};

fn args(url: &str, rest: &[&str]) -> Vec<std::ffi::OsString> {
    ["blog", "--database-url", url].iter().chain(rest).map(Into::into).collect()
}

fn url(dir: &tempfile::TempDir) -> String {
    format!("sqlite://{}?mode=rwc", dir.path().join("cli.sqlite3").display())
}

async fn table_exists(url: &str, table: &str) -> bool {
    let db = caravel_orm::connect(url).await.unwrap();
    let rows = db
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            format!("SELECT name FROM sqlite_master WHERE type='table' AND name='{table}'"),
        ))
        .await
        .unwrap();
    !rows.is_empty()
}

#[tokio::test]
async fn migrate_applies_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let url = url(&dir);
    assert!(!table_exists(&url, "blog_posts").await);
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    assert!(table_exists(&url, "blog_posts").await);
    assert!(table_exists(&url, "admin_users").await);
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    assert_eq!(run_with::<Blog>(args(&url, &["migrate", "--status"])).await, ExitCode::SUCCESS);
}

#[tokio::test]
async fn runserver_refuses_public_bind_without_proxy_flag() {
    let dir = tempfile::tempdir().unwrap();
    let url = url(&dir);
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    let code = run_with::<Blog>(args(&url, &["runserver", "--addr", "0.0.0.0:18999"])).await;
    assert_eq!(code, ExitCode::FAILURE);
}

#[tokio::test]
async fn runserver_refuses_to_start_with_pending_migrations() {
    let dir = tempfile::tempdir().unwrap();
    let code = run_with::<Blog>(args(&url(&dir), &["runserver", "--addr", "127.0.0.1:18998"])).await;
    assert_eq!(code, ExitCode::FAILURE);
}

#[tokio::test]
async fn unknown_commands_fail() {
    let dir = tempfile::tempdir().unwrap();
    assert_ne!(run_with::<Blog>(args(&url(&dir), &["makemigrations"])).await, ExitCode::SUCCESS);
}

#[tokio::test]
async fn grant_revoke_and_permissions_commands_work_and_are_audited() {
    use caravel_admin::{audit::entity as audit_log, auth};
    use sea_orm::EntityTrait;

    let dir = tempfile::tempdir().unwrap();
    let url = url(&dir);
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    let db = caravel_orm::connect(&url).await.unwrap();
    auth::create_user(&db, "carol", "a long enough password", false).await.unwrap();

    // Typos in the model name or action are rejected, not silently stored.
    for bad in [
        ["grant", "--username", "carol", "--model", "psots", "--actions", "view"],
        ["grant", "--username", "carol", "--model", "posts", "--actions", "view,destroy"],
        ["grant", "--username", "nobody", "--model", "posts", "--actions", "view"],
    ] {
        assert_eq!(run_with::<Blog>(args(&url, &bad)).await, ExitCode::FAILURE, "{bad:?}");
    }

    let grant = ["grant", "--username", "carol", "--model", "posts", "--actions", "view,change"];
    assert_eq!(run_with::<Blog>(args(&url, &grant)).await, ExitCode::SUCCESS);
    let (superuser, grants) = caravel_admin::permissions::describe(&db, "carol").await.unwrap();
    assert!(!superuser);
    assert_eq!(grants.len(), 2);
    assert_eq!(
        run_with::<Blog>(args(&url, &["permissions", "--username", "carol"])).await,
        ExitCode::SUCCESS
    );

    let revoke = ["revoke", "--username", "carol", "--model", "posts", "--actions", "change"];
    assert_eq!(run_with::<Blog>(args(&url, &revoke)).await, ExitCode::SUCCESS);
    assert_eq!(caravel_admin::permissions::describe(&db, "carol").await.unwrap().1.len(), 1);

    let log = audit_log::Entity::find().all(&db).await.unwrap();
    let events: Vec<_> = log.iter().map(|e| (e.event.as_str(), e.username.as_str())).collect();
    assert_eq!(events, [("permission_granted", "cli"), ("permission_revoked", "cli")]);
    assert!(log[0].detail.as_deref().unwrap().contains("carol"));
}
