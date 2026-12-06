//! Migration tests against real SQLite files.

use blog::{migrator::Migrator, post};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ConnectionTrait, EntityTrait, PaginatorTrait, Statement};
use sea_orm_migration::MigratorTrait;

async fn file_db(dir: &tempfile::TempDir) -> sea_orm::DatabaseConnection {
    caravel_orm::connect(&format!("sqlite://{}?mode=rwc", dir.path().join("m.sqlite3").display()))
        .await
        .unwrap()
}

#[tokio::test]
async fn creates_expected_schema() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_db(&dir).await;
    Migrator::up(&db, None).await.unwrap();

    let rows = db
        .query_all_raw(Statement::from_string(sea_orm::DbBackend::Sqlite, "PRAGMA table_info(blog_posts)"))
        .await
        .unwrap();
    let cols: Vec<(String, String, i32)> = rows
        .iter()
        .map(|r| {
            (
                r.try_get("", "name").unwrap(),
                r.try_get("", "type").unwrap(),
                r.try_get("", "notnull").unwrap(),
            )
        })
        .collect();
    let names: Vec<_> = cols.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(names, ["id", "title", "content", "published"]);
    assert!(cols.iter().all(|c| c.2 == 1), "all columns NOT NULL: {cols:?}");
    assert!(cols[1].1.to_lowercase().contains("varchar(200)"), "{:?}", cols[1]);

    for t in ["admin_users", "admin_sessions", "seaql_migrations"] {
        db.execute_unprepared(&format!("SELECT 1 FROM {t} LIMIT 1")).await.unwrap();
    }
}

#[tokio::test]
async fn is_repeatable_and_preserves_records() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_db(&dir).await;
    Migrator::up(&db, None).await.unwrap();

    post::ActiveModel {
        title: Set("keep me".into()),
        content: Set("body".into()),
        published: Set(true),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();

    // Re-running is a no-op and must not touch data.
    Migrator::up(&db, None).await.unwrap();
    Migrator::up(&db, None).await.unwrap();
    assert!(Migrator::get_pending_migrations(&db).await.unwrap().is_empty());
    assert_eq!(post::Entity::find().count(&db).await.unwrap(), 1);

    // A fresh connection to the same file still sees the record.
    drop(db);
    let db2 = file_db(&dir).await;
    let p = post::Entity::find().one(&db2).await.unwrap().unwrap();
    assert_eq!((p.title.as_str(), p.published), ("keep me", true));
}

#[tokio::test]
async fn partial_state_resumes_without_data_loss_and_existing_admins_stay_superusers() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_db(&dir).await;
    // Simulate a deployment from before permissions existed: only the first admin
    // migration applied, one account created with the old schema.
    Migrator::up(&db, Some(1)).await.unwrap();
    assert_eq!(Migrator::get_pending_migrations(&db).await.unwrap().len(), 2);
    db.execute_unprepared(
        "INSERT INTO admin_users (username, password_hash, is_active, created_at) VALUES ('old','h',1,0)",
    )
    .await
    .unwrap();

    Migrator::up(&db, None).await.unwrap();
    let users = caravel_admin::auth::user::Entity::find().all(&db).await.unwrap();
    assert_eq!(users.len(), 1, "no rows lost");
    assert!(
        users[0].is_superuser,
        "pre-existing administrators must not be locked out by the new permission system"
    );

    for t in ["admin_permissions", "admin_audit_log"] {
        db.execute_unprepared(&format!("SELECT 1 FROM {t} LIMIT 1")).await.unwrap();
    }
}

#[tokio::test]
async fn model_metadata_matches_the_migrated_schema() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_db(&dir).await;
    Migrator::up(&db, None).await.unwrap();
    let problems = caravel_orm::check_schema::<post::Model>(&db).await.unwrap();
    assert!(problems.is_empty(), "admin metadata drifted from the migration: {problems:#?}");
}
