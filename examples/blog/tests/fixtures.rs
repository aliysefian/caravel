//! Demo data from a JSON file, seen through the real application.

mod common;

use axum::http::StatusCode;
use blog::{note, post};
use caravel_orm::testing::{FRAMEWORK_TABLES, FixtureError, Fixtures};
use common::TestApp;
use sea_orm::{ConnectionTrait, Statement};
use serde_json::json;

const DEMO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/demo.json");

fn fixtures() -> Fixtures {
    Fixtures::new().register::<post::Model>().and_then(Fixtures::register::<note::Model>).unwrap()
}

#[tokio::test]
async fn demo_data_is_served_and_new_posts_continue_after_it() {
    let app = TestApp::new().await;
    assert_eq!(app.user_id("admin").await, 1, "the demo note belongs to the first account");
    assert_eq!(fixtures().load_file(&app.db, DEMO).await.unwrap(), 4);

    let public = app.get("/api/posts", None).await;
    let titles: Vec<_> = public.body.as_array().unwrap().iter().map(|p| p["title"].clone()).collect();
    assert_eq!(titles, ["Release notes", "Welcome"], "the draft stays hidden");

    let s = app.login().await;
    let r = app.get("/admin/api/models/posts/records?q=release", Some(&s)).await;
    assert_eq!(r.body["total"], 1, "the full-text index knows the loaded rows");
    let new = json!({"title": "New", "content": "c", "published": false});
    let r = app.post("/admin/api/models/posts/records", new, Some(&s)).await;
    assert_eq!((r.status, r.body["id"].as_i64()), (StatusCode::CREATED, Some(6)));

    let again = fixtures().load_file(&app.db, DEMO).await;
    assert!(matches!(again, Err(FixtureError::Invalid { index: 0, model: "posts", .. })), "{again:?}");
    let r = app.get("/admin/api/models/notes/records", Some(&s)).await;
    assert_eq!(r.body["total"], 1);
}

/// `FRAMEWORK_TABLES` lives in `caravel-orm`, which does not know the crates that own the tables. A framework
/// migration that adds one must extend the list, or fixtures could write to it.
#[tokio::test]
async fn every_framework_table_is_off_limits_for_fixtures() {
    let app = TestApp::new().await;
    let sql = if app.t.is_postgres() {
        "SELECT tablename AS name FROM pg_tables WHERE schemaname = current_schema()"
    } else {
        "SELECT name FROM sqlite_master WHERE type = 'table'"
    };
    let rows =
        app.db.query_all_raw(Statement::from_string(app.db.get_database_backend(), sql)).await.unwrap();
    let mut tables: Vec<String> = rows.iter().map(|row| row.try_get("", "name").unwrap()).collect();
    tables.retain(|t| !t.starts_with("blog_") && t != "seaql_migrations" && t != "sqlite_sequence");
    tables.sort();
    assert_eq!(tables, FRAMEWORK_TABLES);
}
