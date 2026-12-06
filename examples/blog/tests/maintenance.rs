//! Session purging and audit-log retention, on whichever backend `TestDatabase` selects.

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use caravel_admin::audit::entity as audit_log;
use caravel_admin::auth::{now, session};
use caravel_admin::{prune_audit_log, purge_expired_sessions};
use common::TestApp;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait, IntoActiveModel, PaginatorTrait};

const IDLE: Duration = Duration::from_secs(2 * 60 * 60);

#[tokio::test]
async fn purges_only_dead_sessions() {
    let app = TestApp::new().await;
    let live = app.login().await;
    let expired = app.session_for("admin").await;
    let idle = app.session_for("admin").await;
    assert_eq!(session::Entity::find().count(&app.db).await.unwrap(), 3);

    // Make two of the three dead: one past its absolute lifetime, one idle for too long.
    let mut rows = session::Entity::find().all(&app.db).await.unwrap();
    rows.sort_by_key(|r| r.id);
    let mut a = rows[1].clone().into_active_model();
    a.expires_at = Set(now() - 10);
    a.update(&app.db).await.unwrap();
    let mut b = rows[2].clone().into_active_model();
    b.last_seen_at = Set(now() - 3 * 60 * 60);
    b.update(&app.db).await.unwrap();

    assert_eq!(purge_expired_sessions(&app.db, IDLE).await.unwrap(), 2);
    assert_eq!(session::Entity::find().count(&app.db).await.unwrap(), 1);
    assert_eq!(
        app.get("/admin/api/session", Some(&live)).await.status,
        StatusCode::OK,
        "live session untouched"
    );
    assert_eq!(app.get("/admin/api/session", Some(&expired)).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.get("/admin/api/session", Some(&idle)).await.status, StatusCode::UNAUTHORIZED);

    assert_eq!(purge_expired_sessions(&app.db, IDLE).await.unwrap(), 0, "idempotent");
}

async fn insert_audit(app: &TestApp, at: i64, event: &str) {
    audit_log::ActiveModel {
        at: Set(at),
        username: Set("someone".into()),
        event: Set(event.into()),
        ..Default::default()
    }
    .insert(&app.db)
    .await
    .unwrap();
}

#[tokio::test]
async fn prunes_old_audit_entries_and_records_that_it_did() {
    let app = TestApp::new().await;
    let day = 86_400;
    insert_audit(&app, now() - 100 * day, "old-a").await;
    insert_audit(&app, now() - 91 * day, "old-b").await;
    insert_audit(&app, now() - 10 * day, "recent").await;

    assert_eq!(prune_audit_log(&app.db, 90).await.unwrap(), 2);

    let events: Vec<String> =
        audit_log::Entity::find().all(&app.db).await.unwrap().into_iter().map(|e| e.event).collect();
    assert!(events.contains(&"recent".to_owned()));
    assert!(!events.iter().any(|e| e.starts_with("old-")));
    let note = audit_log::Entity::find()
        .all(&app.db)
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.event == "audit_pruned")
        .expect("pruning must leave a trace");
    assert_eq!(note.username, "system");
    assert!(note.detail.unwrap().contains("\"deleted\":2"));

    // Nothing left to prune: nothing deleted, and no new "pruned" noise.
    let before = audit_log::Entity::find().count(&app.db).await.unwrap();
    assert_eq!(prune_audit_log(&app.db, 90).await.unwrap(), 0);
    assert_eq!(audit_log::Entity::find().count(&app.db).await.unwrap(), before);
}
