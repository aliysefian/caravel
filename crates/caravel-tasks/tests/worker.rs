//! Background jobs against a real Redis and a real database. Set `CARAVEL_TEST_REDIS_URL`
//! (and optionally `CARAVEL_TEST_DATABASE_URL` for PostgreSQL); without Redis these tests are skipped.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use caravel_admin::audit::entity as audit_log;
use caravel_admin::auth::{self, now, session};
use caravel_orm::testing::TestDatabase;
use caravel_tasks::apalis::layers::retry::RetryPolicy;
use caravel_tasks::apalis::prelude::*;
use caravel_tasks::{MaintenanceOptions, TaskContext, run_maintenance, wait_for_shutdown};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait, PaginatorTrait};
use sea_orm_migration::prelude::*;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

struct Migrator;
#[async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        caravel_admin::migrations()
    }
}

/// Phase timing, so a slow CI run shows *where* the time went (the CI failure annotation includes these lines).
struct Phases(&'static str, std::time::Instant);
impl Phases {
    fn new(test: &'static str) -> Self {
        Self(test, std::time::Instant::now())
    }
    fn mark(&self, phase: &str) {
        eprintln!("TIMING {} {phase}: {:?}", self.0, self.1.elapsed());
    }
}

fn redis_url() -> Option<String> {
    let url = std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty());
    if url.is_none() {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_URL to run the background-job tests");
    }
    url
}

/// Unique queue namespace per test: Redis outlives test runs, so stale jobs must never be picked up.
fn namespace(label: &str) -> String {
    format!("caravel-test:{label}:{}:{}", std::process::id(), now())
}

async fn context(url: &str, label: &str) -> (TestDatabase, TaskContext) {
    let t = TestDatabase::new().await;
    Migrator::up(&t.db, None).await.unwrap();
    let ctx = TaskContext::new(t.db.clone(), url).with_namespace(namespace(label));
    (t, ctx)
}

async fn eventually<F, Fut>(what: &str, timeout: Duration, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for: {what}");
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Flaky {
    label: String,
}

// apalis injects shared state by *type*, so counters need distinct types.
#[derive(Clone)]
struct Attempts(Arc<AtomicUsize>);
#[derive(Clone)]
struct Successes(Arc<AtomicUsize>);

async fn flaky(job: Flaky, attempts: Data<Attempts>, done: Data<Successes>) -> Result<(), BoxDynError> {
    let n = attempts.0.0.fetch_add(1, Ordering::SeqCst);
    if n == 0 {
        return Err(format!("transient failure for {}", job.label).into());
    }
    done.0.0.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

async fn stop(rx: watch::Receiver<bool>) -> Result<(), std::io::Error> {
    wait_for_shutdown(rx).await;
    Ok(())
}

#[tokio::test]
async fn jobs_are_durable_and_failed_jobs_are_retried() {
    let Some(url) = redis_url() else { return };
    let ph = Phases::new("durable");
    let (_t, ctx) = context(&url, "retry").await;
    ph.mark("database+migrations ready");

    // Enqueue BEFORE any worker exists: the job must survive in Redis until one starts.
    ctx.enqueue(Flaky { label: "first".into() }).await.unwrap();
    ph.mark("enqueued");

    let (attempts, done) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (tx, rx) = watch::channel(false);
    let worker = WorkerBuilder::new(format!("test-flaky-{}", std::process::id()))
        .backend(ctx.queue::<Flaky>().await.unwrap())
        .data(Attempts(attempts.clone()))
        .data(Successes(done.clone()))
        .retry(RetryPolicy::retries(3))
        .build(flaky);
    let handle = tokio::spawn(worker.run_until(stop(rx)));
    ph.mark("worker spawned");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while done.load(Ordering::SeqCst) == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        (attempts.load(Ordering::SeqCst), done.load(Ordering::SeqCst)),
        (2, 1),
        "(attempts, successes): expected one failure then one successful retry"
    );

    ph.mark("job finished");
    tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(10), handle)
        .await
        .expect("worker stops on shutdown")
        .unwrap()
        .unwrap();
    ph.mark("worker stopped");
}

#[tokio::test]
async fn queues_are_isolated_by_namespace() {
    let Some(url) = redis_url() else { return };
    let t = TestDatabase::new().await;
    let a = TaskContext::new(t.db.clone(), url.as_str()).with_namespace(namespace("iso-a"));
    let b = TaskContext::new(t.db.clone(), url.as_str()).with_namespace(namespace("iso-b"));

    a.enqueue(Flaky { label: "for-a".into() }).await.unwrap();

    // A worker on namespace B must never see A's job...
    let (seen_b, done_b) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (tx, rx) = watch::channel(false);
    let worker_b = WorkerBuilder::new(format!("test-iso-b-{}", std::process::id()))
        .backend(b.queue::<Flaky>().await.unwrap())
        .data(Attempts(seen_b.clone()))
        .data(Successes(done_b.clone()))
        .build(flaky);
    let handle = tokio::spawn(worker_b.run_until(stop(rx)));
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(seen_b.load(Ordering::SeqCst), 0, "namespace B must not receive namespace A's job");
    tx.send(true).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(10), handle).await;
}

async fn insert_session(
    db: &sea_orm::DatabaseConnection,
    user_id: i32,
    tag: &str,
    expires_at: i64,
    last_seen: i64,
) {
    session::ActiveModel {
        token_hash: Set(format!("{tag}-{:0>40}", std::process::id())),
        user_id: Set(user_id),
        csrf_token: Set("c".repeat(64)),
        created_at: Set(now() - 100),
        last_seen_at: Set(last_seen),
        expires_at: Set(expires_at),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
}

#[tokio::test]
async fn the_maintenance_worker_purges_sessions_and_prunes_the_audit_log_then_shuts_down_cleanly() {
    let Some(url) = redis_url() else { return };
    let ph = Phases::new("maintenance");
    let (t, ctx) = context(&url, "maint").await;
    let db = &t.db;
    ph.mark("database+migrations ready");
    auth::create_admin_user(db, "admin", "a long enough password").await.unwrap();
    let user_id = auth::user::Entity::find().one(db).await.unwrap().unwrap().id;

    insert_session(db, user_id, "live", now() + 3600, now()).await;
    insert_session(db, user_id, "expired", now() - 10, now() - 20).await;
    insert_session(db, user_id, "idle", now() + 3600, now() - 3 * 3600).await;
    for (event, age_days) in [("ancient", 400), ("recent", 2)] {
        audit_log::ActiveModel {
            at: Set(now() - age_days * 86_400),
            username: Set("someone".into()),
            event: Set(event.into()),
            ..Default::default()
        }
        .insert(db)
        .await
        .unwrap();
    }

    let opts = MaintenanceOptions {
        audit_retention_days: Some(30),
        // Cron is minute-granular (ADR-0023): the first tick is the next UTC minute boundary,
        // up to 60 s away, so the waits below must allow for that.
        purge_sessions_cron: "* * * * *".into(),
        prune_audit_cron: "* * * * *".into(),
        ..Default::default()
    };
    let (tx, rx) = watch::channel(false);
    let ctx2 = ctx.clone();
    let handle = tokio::spawn(async move { run_maintenance(&ctx2, opts, rx).await });

    eventually("dead sessions to be purged", Duration::from_secs(130), || async {
        session::Entity::find().count(db).await.unwrap() == 1
    })
    .await;
    ph.mark("sessions purged");
    eventually("old audit entries to be pruned", Duration::from_secs(130), || async {
        let events: Vec<String> =
            audit_log::Entity::find().all(db).await.unwrap().into_iter().map(|e| e.event).collect();
        !events.contains(&"ancient".to_owned()) && events.contains(&"recent".to_owned())
    })
    .await;
    ph.mark("audit pruned");
    assert!(
        audit_log::Entity::find().all(db).await.unwrap().iter().any(|e| e.event == "audit_pruned"),
        "pruning must leave a trace in the log"
    );
    let survivor = session::Entity::find().one(db).await.unwrap().unwrap();
    assert!(survivor.token_hash.starts_with("live-"), "only the live session may remain");

    tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(15), handle)
        .await
        .expect("run_maintenance must return after shutdown")
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn without_a_retention_setting_the_audit_log_is_never_pruned() {
    let Some(url) = redis_url() else { return };
    let (t, ctx) = context(&url, "noretention").await;
    let db = &t.db;
    audit_log::ActiveModel {
        at: Set(now() - 900 * 86_400),
        username: Set("someone".into()),
        event: Set("very-old".into()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();

    let opts = MaintenanceOptions {
        audit_retention_days: None,
        purge_sessions_cron: "* * * * *".into(),
        prune_audit_cron: "* * * * *".into(),
        ..Default::default()
    };
    let (tx, rx) = watch::channel(false);
    let handle = tokio::spawn(async move { run_maintenance(&ctx, opts, rx).await });
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(audit_log::Entity::find().count(db).await.unwrap(), 1, "deleting evidence must be opt-in");
    tx.send(true).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(15), handle).await;
}
