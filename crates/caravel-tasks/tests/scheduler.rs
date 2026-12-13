//! The one-enqueue-per-tick guarantee across worker instances (ADR-0023).
//!
//! The contention test needs `CARAVEL_TEST_REDIS_URL`; without it these tests are skipped with a
//! message. The startup-validation tests need nothing at all: validation happens before any
//! connection is opened. No database is involved anywhere — a worker never touches one here.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use caravel_tasks::apalis::prelude::*;
use caravel_tasks::{DeclaredSchedule, TaskContext, TaskError, run_scheduler};
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

/// The job a schedule enqueues; the test only counts occurrences.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct TickJob {
    tick: i64,
}

#[derive(Clone)]
struct Seen(Arc<AtomicUsize>);

async fn count(_job: TickJob, seen: Data<Seen>) -> Result<(), BoxDynError> {
    seen.0.0.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

fn epoch() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

fn redis_url() -> Option<String> {
    std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty())
}

/// Two scheduler instances over one namespace: every minute boundary produces exactly one job,
/// never two. The window spans at least two boundaries, so a missing lock shows up as double
/// the expected count.
#[tokio::test]
async fn two_instances_enqueue_exactly_once_per_tick() {
    let Some(url) = redis_url() else {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_URL to run the scheduler tests");
        return;
    };
    // Unique namespace per run: Redis outlives test runs, so stale claims must never be seen.
    let namespace = format!("caravel-test:scheduler:{}:{}", std::process::id(), epoch());
    let ctx = TaskContext::new(DatabaseConnection::default(), url).with_namespace(namespace);

    // A consumer that counts whatever the schedules enqueue.
    let seen = Arc::new(AtomicUsize::new(0));
    let (stop_worker, rx_worker) = watch::channel(false);
    let counter = WorkerBuilder::new(format!("test-scheduler-count-{}", std::process::id()))
        .backend(ctx.queue::<TickJob>().await.unwrap())
        .data(Seen(seen.clone()))
        .build(count);
    let worker = tokio::spawn(async move {
        let _ = counter
            .run_until(async {
                caravel_tasks::wait_for_shutdown(rx_worker).await;
                Ok::<(), std::io::Error>(())
            })
            .await;
    });

    // Two scheduler instances, each with its own shutdown flag, same namespace and expression.
    let schedules = vec![DeclaredSchedule::job("tick", "* * * * *", TickJob { tick: 0 })];
    let (tx, rx) = watch::channel(false);
    let mut instances = Vec::new();
    for _ in 0..2 {
        let ctx = ctx.clone();
        let schedules = schedules.clone();
        let rx = rx.clone();
        instances.push(tokio::spawn(async move { run_scheduler(&ctx, schedules, rx).await }));
    }

    // Watch a window that spans at least two minute boundaries: with a working lock the count
    // tracks the boundaries (±1 for the in-flight last tick); a missing lock doubles it.
    let start = epoch();
    tokio::time::sleep(Duration::from_secs(125)).await;
    tx.send(true).unwrap();
    for h in instances {
        h.await.unwrap().unwrap();
    }
    // Let the last in-flight job land, then the count is final.
    tokio::time::sleep(Duration::from_secs(3)).await;
    stop_worker.send(true).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;

    let boundaries = (epoch() / 60) - (start / 60);
    assert!(boundaries >= 2, "the window must span at least two minute boundaries, spanned {boundaries}");
    let n = seen.load(Ordering::SeqCst);
    assert!(
        (n as i64 - boundaries).abs() <= 1,
        "expected one enqueue per tick across both instances: {n} jobs for {boundaries} boundary(ies)"
    );
}

/// Validation is a startup error, before any Redis connection: no services needed.
#[tokio::test]
async fn invalid_expressions_and_duplicate_names_are_startup_errors() {
    let ctx = TaskContext::new(DatabaseConnection::default(), "redis://127.0.0.1:1");
    let (tx, rx) = watch::channel(false);
    drop(tx);

    let err = run_scheduler(&ctx, vec![DeclaredSchedule::job("bad", "not a cron", TickJob { tick: 0 })], rx)
        .await
        .unwrap_err();
    assert!(matches!(err, TaskError::Schedule { .. }), "invalid cron must be a startup error, got {err:?}");

    let good = DeclaredSchedule::job("dup", "* * * * *", TickJob { tick: 0 });
    let err = run_scheduler(&ctx, vec![good.clone(), good], watch::channel(false).1).await.unwrap_err();
    assert!(
        matches!(err, TaskError::Schedule { .. }),
        "duplicate names must be a startup error, got {err:?}"
    );

    // No schedules at all: nothing to validate, and no connection is ever opened.
    run_scheduler(&ctx, vec![], watch::channel(false).1).await.unwrap();
}
