//! The public page against a real database: SQLite, or PostgreSQL when `CARAVEL_TEST_DATABASE_URL` is set.

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use caravel_admin::AdminConfig;
use caravel_orm::testing::{Factory, TestDatabase};
use sea_orm::ActiveValue::Set;
use sea_orm_migration::MigratorTrait;
use tower::ServiceExt;
use {{crate_name}}::{migrator::Migrator, note, settings::Settings};

fn notes() -> Factory<note::Model> {
    Factory::new(|n| note::ActiveModel {
        title: Set(format!("Note {n}")),
        body: Set("text".into()),
        ..Default::default()
    })
}

async fn get(app: &Router, uri: &str) -> (StatusCode, String) {
    let request = Request::get(uri).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8(body.into()).unwrap())
}

#[tokio::test]
async fn the_page_counts_the_notes_and_shows_none() {
    let t = TestDatabase::new().await;
    Migrator::up(&t.db, None).await.unwrap();
    notes().create_many(&t.db, 3, |_, _| {}).await.unwrap();

    let settings = Settings { title: "Q & A".into() };
    let app = {{crate_name}}::router(t.db.clone(), AdminConfig::default(), &settings);
    let (status, html) = get(&app, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("<h1>Q &amp; A</h1>") && html.contains("There are 3 notes."), "{html}");
    assert!(!html.contains("Note 1"), "{html}");

    let (_, link) = html.split_once("<link rel=\"stylesheet\" href=\"").unwrap();
    let (css, _) = link.split_once('"').unwrap();
    assert_eq!(get(&app, css).await.0, StatusCode::OK);
}
