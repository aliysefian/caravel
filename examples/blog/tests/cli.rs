//! Command-runner behaviour (`migrate`, `runserver` policy) through the library API.

use std::process::ExitCode;

use blog::Blog;
use caravel_cli::run_with;
use caravel_orm::testing::TestDatabase;
use sea_orm::ConnectionTrait;

fn args(url: &str, rest: &[&str]) -> Vec<std::ffi::OsString> {
    ["blog", "--database-url", url].iter().chain(rest).map(Into::into).collect()
}

/// A table exists iff selecting from it works (portable across SQLite and PostgreSQL).
async fn table_exists(url: &str, table: &str) -> bool {
    let db = caravel_orm::connect(url).await.unwrap();
    db.execute_unprepared(&format!("SELECT 1 FROM {table} LIMIT 1")).await.is_ok()
}

#[tokio::test]
async fn migrate_applies_and_is_idempotent() {
    let t = TestDatabase::new().await;
    let url = t.url.clone();
    assert!(!table_exists(&url, "blog_posts").await);
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    assert!(table_exists(&url, "blog_posts").await);
    assert!(table_exists(&url, "admin_users").await);
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    assert_eq!(run_with::<Blog>(args(&url, &["migrate", "--status"])).await, ExitCode::SUCCESS);
}

#[tokio::test]
async fn runserver_refuses_public_bind_without_proxy_flag() {
    let t = TestDatabase::new().await;
    let url = t.url.clone();
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    let code = run_with::<Blog>(args(&url, &["runserver", "--addr", "0.0.0.0:18999"])).await;
    assert_eq!(code, ExitCode::FAILURE);
}

#[tokio::test]
async fn runserver_refuses_to_start_with_pending_migrations() {
    let t = TestDatabase::new().await;
    let code = run_with::<Blog>(args(&t.url, &["runserver", "--addr", "127.0.0.1:18998"])).await;
    assert_eq!(code, ExitCode::FAILURE);
}

#[tokio::test]
async fn unknown_commands_fail() {
    let t = TestDatabase::new().await;
    assert_ne!(run_with::<Blog>(args(&t.url, &["makemigrations"])).await, ExitCode::SUCCESS);
}

#[tokio::test]
async fn grant_revoke_and_permissions_commands_work_and_are_audited() {
    use caravel_admin::{audit::entity as audit_log, auth};
    use sea_orm::EntityTrait;

    let t = TestDatabase::new().await;
    let url = t.url.clone();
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

#[tokio::test]
async fn runserver_rejects_a_malformed_redis_url_at_startup() {
    let t = TestDatabase::new().await;
    assert_eq!(run_with::<Blog>(args(&t.url, &["migrate"])).await, ExitCode::SUCCESS);
    let code = run_with::<Blog>(args(
        &t.url,
        &["runserver", "--addr", "127.0.0.1:18996", "--redis-url", "not a url"],
    ))
    .await;
    assert_eq!(code, ExitCode::FAILURE);
}

#[tokio::test]
async fn worker_refuses_a_malformed_redis_url_and_pending_migrations() {
    let t = TestDatabase::new().await;
    // Not migrated yet: refuse.
    let code = run_with::<Blog>(args(&t.url, &["worker", "--redis-url", "redis://127.0.0.1:6379/0"])).await;
    assert_eq!(code, ExitCode::FAILURE, "pending migrations");
    assert_eq!(run_with::<Blog>(args(&t.url, &["migrate"])).await, ExitCode::SUCCESS);
    let code = run_with::<Blog>(args(&t.url, &["worker", "--redis-url", "not a url"])).await;
    assert_eq!(code, ExitCode::FAILURE, "malformed URL");
    // And without any Redis URL at all (clap requires it).
    let code = run_with::<Blog>(args(&t.url, &["worker"])).await;
    assert_ne!(code, ExitCode::SUCCESS);
}
