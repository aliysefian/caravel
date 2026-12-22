//! The blog's own background job, run through the same `Project::run_workers` hook `caravel worker` uses.
//! Needs `CARAVEL_TEST_REDIS_URL`; skipped with a message otherwise. The TLS variant
//! (`the_applications_own_job_runs_over_tls`) needs `CARAVEL_TEST_REDIS_TLS_URL` instead.

use std::time::Duration;

use blog::{Blog, jobs::PostDigest, migrator::Migrator, post};
use caravel_admin::audit::entity as audit_log;
use caravel_cli::{Project, TaskContext, WorkerRuntime};
use caravel_orm::testing::TestDatabase;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
use sea_orm_migration::MigratorTrait;
use tokio::sync::watch;

fn env_url(var: &str) -> Option<String> {
    let url = std::env::var(var).ok().filter(|u| !u.is_empty());
    if url.is_none() {
        eprintln!("SKIPPED: set {var} to run the background-job tests");
    }
    url
}

/// Enqueue the blog's own job, run the real workers, and assert the run completed (its audit row).
async fn the_applications_own_job_runs(url: &str, ns_label: &str) {
    let t = TestDatabase::new().await;
    Migrator::up(&t.db, None).await.unwrap();
    for (title, published) in [("a", true), ("b", true), ("draft", false)] {
        post::ActiveModel {
            title: Set(title.into()),
            content: Set("x".into()),
            published: Set(published),
            ..Default::default()
        }
        .insert(&t.db)
        .await
        .unwrap();
    }

    let ctx = TaskContext::new(t.db.clone(), url).with_namespace(format!(
        "caravel-test:{ns_label}:{}:{}",
        std::process::id(),
        caravel_admin::auth::now()
    ));
    let (stop, shutdown) = watch::channel(false);
    let rt =
        WorkerRuntime { ctx: ctx.clone(), maintenance: Default::default(), schedules: Vec::new(), shutdown };
    let workers = tokio::spawn(<Blog as Project>::run_workers(rt));

    ctx.enqueue(PostDigest { requested_by: "test".into() }).await.unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let entry = loop {
        let found = audit_log::Entity::find()
            .all(&t.db)
            .await
            .unwrap()
            .into_iter()
            .find(|e| e.event == "post_digest");
        if let Some(e) = found {
            break e;
        }
        assert!(tokio::time::Instant::now() < deadline, "the PostDigest job never ran");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let detail = entry.detail.unwrap();
    assert!(detail.contains("\"published\":2") && detail.contains("\"requested_by\":\"test\""), "{detail}");
    assert_eq!(entry.username, "worker");

    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(15), workers)
        .await
        .expect("workers stop on shutdown")
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn the_applications_own_job_runs_next_to_the_maintenance_workers() {
    let Some(url) = env_url("CARAVEL_TEST_REDIS_URL") else { return };
    the_applications_own_job_runs(&url, "blog-jobs").await;
}

#[tokio::test]
async fn the_applications_own_job_runs_over_tls() {
    let Some(url) = env_url("CARAVEL_TEST_REDIS_TLS_URL") else { return };
    the_applications_own_job_runs(&url, "blog-jobs-tls").await;
}
