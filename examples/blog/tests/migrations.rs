//! Migration tests against real databases: SQLite by default, PostgreSQL when
//! `CARAVEL_TEST_DATABASE_URL` is set (see `caravel_orm::testing`).

use blog::{comment, migrator::Migrator, note, post};
use caravel_orm::testing::TestDatabase;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ConnectionTrait, EntityTrait, PaginatorTrait, Statement};
use sea_orm_migration::MigratorTrait;

/// SQLite-specific: asserts the exact declared column types via `PRAGMA table_info`.
#[tokio::test]
async fn creates_expected_schema_sqlite() {
    let t = TestDatabase::sqlite().await;
    let db = &t.db;
    Migrator::up(db, None).await.unwrap();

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
    assert_eq!(names, ["id", "title", "content", "published", "cover", "attachment"]);
    let nullable: Vec<_> = cols.iter().filter(|c| c.2 == 0).map(|c| c.0.as_str()).collect();
    assert_eq!(nullable, ["cover", "attachment"], "a post exists before its files: {cols:?}");
    assert!(cols[1].1.to_lowercase().contains("varchar(200)"), "{:?}", cols[1]);

    for table in [
        "admin_users",
        "admin_sessions",
        "admin_permissions",
        "admin_audit_log",
        "blog_notes",
        "blog_comments",
        "seaql_migrations",
    ] {
        db.execute_unprepared(&format!("SELECT 1 FROM {table} LIMIT 1")).await.unwrap();
    }
}

#[tokio::test]
async fn creates_all_tables() {
    let t = TestDatabase::new().await;
    Migrator::up(&t.db, None).await.unwrap();
    for table in [
        "blog_posts",
        "blog_notes",
        "blog_comments",
        "admin_users",
        "admin_sessions",
        "admin_permissions",
        "admin_audit_log",
        "seaql_migrations",
    ] {
        t.db.execute_unprepared(&format!("SELECT 1 FROM {table} LIMIT 1")).await.unwrap();
    }
}

#[tokio::test]
async fn creates_backend_full_text_schema() {
    let t = TestDatabase::new().await;
    Migrator::up(&t.db, None).await.unwrap();
    let sql = match t.db.get_database_backend() {
        sea_orm::DbBackend::Sqlite => {
            let row =
                t.db.query_one_raw(Statement::from_string(
                    sea_orm::DbBackend::Sqlite,
                    "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'blog_posts_fts'",
                ))
                .await
                .unwrap()
                .expect("FTS5 table");
            let triggers =
                t.db.query_all_raw(Statement::from_string(
                    sea_orm::DbBackend::Sqlite,
                    "SELECT name FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'blog_posts_fts_%'",
                ))
                .await
                .unwrap();
            assert_eq!(triggers.len(), 3, "insert/update/delete synchronization triggers");
            row.try_get::<String>("", "sql").unwrap()
        }
        sea_orm::DbBackend::Postgres => {
            let row = t
                .db
                .query_one_raw(Statement::from_string(
                    sea_orm::DbBackend::Postgres,
                    "SELECT indexdef FROM pg_indexes WHERE tablename = 'blog_posts' AND indexname = 'blog_posts_fts'",
                ))
                .await
                .unwrap()
                .expect("GIN full-text index");
            row.try_get::<String>("", "indexdef").unwrap()
        }
        _ => unreachable!(),
    };
    let normalized = sql.to_lowercase();
    assert!(normalized.contains("fts5") || normalized.contains("using gin"), "{sql}");
}

#[tokio::test]
async fn is_repeatable_and_preserves_records() {
    let t = TestDatabase::new().await;
    let db = &t.db;
    Migrator::up(db, None).await.unwrap();

    post::ActiveModel {
        title: Set("keep me".into()),
        content: Set("body".into()),
        published: Set(true),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();

    // Re-running is a no-op and must not touch data.
    Migrator::up(db, None).await.unwrap();
    Migrator::up(db, None).await.unwrap();
    assert!(Migrator::get_pending_migrations(db).await.unwrap().is_empty());
    assert_eq!(post::Entity::find().count(db).await.unwrap(), 1);

    // A brand-new connection to the same database still sees the record.
    let db2 = caravel_orm::connect(&t.url).await.unwrap();
    let p = post::Entity::find().one(&db2).await.unwrap().unwrap();
    assert_eq!((p.title.as_str(), p.published), ("keep me", true));
}

#[tokio::test]
async fn partial_state_resumes_without_data_loss_and_existing_admins_stay_superusers() {
    let t = TestDatabase::new().await;
    let db = &t.db;
    // Simulate a deployment from before permissions existed: only the first admin
    // migration applied, one account created with the old schema.
    Migrator::up(db, Some(1)).await.unwrap();
    assert_eq!(Migrator::get_pending_migrations(db).await.unwrap().len(), 11);
    db.execute_unprepared(
        "INSERT INTO admin_users (username, password_hash, is_active, created_at) VALUES ('old','h',TRUE,0)",
    )
    .await
    .unwrap();

    Migrator::up(db, None).await.unwrap();
    let users = caravel_admin::auth::user::Entity::find().all(db).await.unwrap();
    assert_eq!(users.len(), 1, "no rows lost");
    assert!(
        users[0].is_superuser,
        "pre-existing administrators must not be locked out by the new permission system"
    );
    assert!(
        users[0].is_staff,
        "pre-existing administrators must not be locked out by the staff flag (ADR-0021)"
    );

    assert_eq!(users[0].email, None);

    for table in ["admin_permissions", "admin_audit_log"] {
        db.execute_unprepared(&format!("SELECT 1 FROM {table} LIMIT 1")).await.unwrap();
    }
}

#[tokio::test]
async fn model_metadata_matches_the_migrated_schema() {
    let t = TestDatabase::new().await;
    Migrator::up(&t.db, None).await.unwrap();
    let problems = caravel_orm::check_schema::<post::Model>(&t.db).await.unwrap();
    assert!(problems.is_empty(), "admin metadata drifted from the migration: {problems:#?}");
    let problems = caravel_orm::check_schema::<note::Model>(&t.db).await.unwrap();
    assert!(problems.is_empty(), "admin metadata drifted from the migration: {problems:#?}");
    let problems = caravel_orm::check_schema::<comment::Model>(&t.db).await.unwrap();
    assert!(problems.is_empty(), "admin metadata drifted from the migration: {problems:#?}");
}

/// The only rules the metadata cannot express are the triggers that maintain SQLite's full-text index.
#[tokio::test]
async fn no_unknown_check_constraints_or_triggers() {
    let t = TestDatabase::new().await;
    Migrator::up(&t.db, None).await.unwrap();
    let triggers: &[&str] =
        if t.is_postgres() { &[] } else { &["blog_posts_fts_ai", "blog_posts_fts_ad", "blog_posts_fts_au"] };
    let mut problems = caravel_orm::check_table_rules::<post::Model>(&t.db, triggers).await.unwrap();
    problems.extend(caravel_orm::check_table_rules::<note::Model>(&t.db, &[]).await.unwrap());
    problems.extend(caravel_orm::check_table_rules::<comment::Model>(&t.db, &[]).await.unwrap());
    assert_eq!(problems, Vec::<String>::new());
}

#[tokio::test]
async fn down_migrations_remove_what_up_created() {
    let t = TestDatabase::new().await;
    let db = &t.db;
    Migrator::up(db, None).await.unwrap();
    Migrator::down(db, None).await.unwrap();
    for table in [
        "blog_posts",
        "blog_notes",
        "blog_comments",
        "admin_users",
        "admin_sessions",
        "admin_permissions",
        "admin_audit_log",
        "auth_totp",
        "auth_totp_recovery_codes",
        "auth_login_challenges",
    ] {
        assert!(
            db.execute_unprepared(&format!("SELECT 1 FROM {table} LIMIT 1")).await.is_err(),
            "{table} still exists"
        );
    }
    // ...and up works again from scratch.
    Migrator::up(db, None).await.unwrap();
}
