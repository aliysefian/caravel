//! Declared cron schedules with a single-enqueuer guarantee across instances (ADR-0023).
//!
//! Every worker instance runs the scheduler, but only the holder of a Redis lock (`SET NX PX`,
//! keyed by namespace, schedule name and tick) enqueues the job; the others skip. The lock TTL
//! is the tick interval, so a crashed leader costs at most one tick. Missed ticks (all workers
//! down) are **not** replayed: catch-up semantics are the job's business. Delivery stays
//! at-least-once, exactly as ADR-0013 states.
//!
//! Instances whose clocks differ materially may disagree about which tick it is and double-enqueue;
//! jobs must be idempotent regardless (they are, by ADR-0013).

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use redis::aio::ConnectionManager;
use serde::{Serialize, de::DeserializeOwned};

use crate::{CronExpr, Shutdown, TaskContext, TaskError, wait_for_shutdown};

/// Enqueues the job of a schedule on each tick. `&TaskContext` gives access to the queue; the
/// returned future must complete promptly (a stuck enqueue blocks only that schedule's ticks).
pub type ScheduleEnqueue = Arc<
    dyn for<'a> Fn(&'a TaskContext) -> Pin<Box<dyn Future<Output = Result<(), TaskError>> + Send + 'a>>
        + Send
        + Sync,
>;

/// A declared schedule: a name, a five-field cron expression in UTC, and how to enqueue the job.
///
/// Names identify the schedule in the single-enqueuer lock (`<namespace>:schedule:<name>:<tick>`);
/// two schedules with the same name in one namespace fight over one lock. Build one with
/// [`DeclaredSchedule::job`] for a fixed job, or fill the fields yourself for a computed one.
#[derive(Clone)]
pub struct DeclaredSchedule {
    pub name: String,
    /// Five-field cron expression, parsed at startup (an invalid expression is a startup error).
    pub cron: String,
    pub enqueue: ScheduleEnqueue,
}

impl DeclaredSchedule {
    /// A schedule that pushes the same fixed job on every tick. The job type must also implement
    /// `DeserializeOwned` so the worker can consume the queue it lands on.
    pub fn job<T>(name: &str, cron: &str, job: T) -> Self
    where
        T: Serialize + DeserializeOwned + Clone + Send + Sync + Unpin + 'static,
    {
        let job = Arc::new(job);
        Self {
            name: name.to_owned(),
            cron: cron.to_owned(),
            enqueue: Arc::new(move |ctx: &TaskContext| {
                let job = Arc::clone(&job);
                Box::pin(async move { ctx.enqueue((*job).clone()).await })
            }),
        }
    }
}

/// Run the declared schedules until `shutdown` fires: one task per schedule, each sleeping until
/// its next UTC tick, claiming that tick through Redis, and enqueuing only for the claimant.
///
/// All expressions are parsed and all names checked for duplicates up front: an invalid schedule
/// is a startup error ([`TaskError::Schedule`]), never a runtime one. An empty list returns
/// `Ok(())` immediately without touching Redis.
pub async fn run_scheduler(
    ctx: &TaskContext,
    schedules: Vec<DeclaredSchedule>,
    shutdown: Shutdown,
) -> Result<(), TaskError> {
    if schedules.is_empty() {
        return Ok(());
    }
    // Startup validation: every expression parses, every name is unique.
    let mut names: HashSet<String> = HashSet::with_capacity(schedules.len());
    let mut validated = Vec::with_capacity(schedules.len());
    for sched in schedules {
        let expr = CronExpr::parse(&sched.cron)
            .map_err(|e| TaskError::Schedule { name: sched.name.clone(), reason: e.to_string() })?;
        if !names.insert(sched.name.clone()) {
            return Err(TaskError::Schedule { name: sched.name, reason: "duplicate schedule name".into() });
        }
        validated.push((sched.name, expr, sched.enqueue));
    }

    let conn = Arc::new(redis_connection(&ctx.redis_url).await?);
    let mut handles = Vec::with_capacity(validated.len());
    for (name, expr, enqueue) in validated {
        let conn = Arc::clone(&conn);
        let ctx = ctx.clone();
        let shutdown = shutdown.clone();
        handles.push(tokio::spawn(schedule_loop(conn, ctx, name, expr, enqueue, shutdown)));
    }
    for h in handles {
        // First `?` maps a panic (JoinError); the second unwraps the task's own result.
        h.await.map_err(|e| TaskError::Worker(e.to_string()))??;
    }
    Ok(())
}

async fn redis_connection(url: &str) -> Result<ConnectionManager, TaskError> {
    let client = redis::Client::open(url).map_err(|e| TaskError::Redis(e.to_string()))?;
    client.get_connection_manager().await.map_err(|e| TaskError::Redis(e.to_string()))
}

/// One schedule's tick loop: sleep until the next tick, claim it, enqueue, repeat.
async fn schedule_loop(
    conn: Arc<ConnectionManager>,
    ctx: TaskContext,
    name: String,
    expr: CronExpr,
    enqueue: ScheduleEnqueue,
    shutdown: Shutdown,
) -> Result<(), TaskError> {
    loop {
        let Some(next) = expr.next_after(Utc::now()) else {
            tracing::warn!(schedule = %name, "cron expression matches no future time; schedule stopped");
            return Ok(());
        };
        let sleep = tokio::time::sleep_until(instant_for(next));
        tokio::pin!(sleep);
        tokio::select! {
            _ = &mut sleep => {}
            _ = wait_for_shutdown(shutdown.clone()) => return Ok(()),
        }
        fire(&conn, &ctx, &name, &expr, &enqueue, next).await;
    }
}

fn instant_for(next: DateTime<Utc>) -> tokio::time::Instant {
    let wait = next.signed_duration_since(Utc::now()).to_std().unwrap_or(Duration::ZERO);
    tokio::time::Instant::now() + wait
}

/// Claim `tick` through Redis and, only for the claimant, enqueue the job. Every failure mode
/// (Redis down, enqueue error) logs a warning and skips the tick: missed ticks are not replayed.
async fn fire(
    conn: &Arc<ConnectionManager>,
    ctx: &TaskContext,
    name: &str,
    expr: &CronExpr,
    enqueue: &ScheduleEnqueue,
    tick: DateTime<Utc>,
) {
    let key = format!("{}:schedule:{}:{}", ctx.namespace, name, tick.timestamp());
    // The lock TTL is the tick interval: the gap to the next tick after this one.
    let ttl = expr
        .next_after(tick)
        .and_then(|next| next.signed_duration_since(tick).to_std().ok())
        .filter(|d| !d.is_zero())
        .unwrap_or(Duration::from_secs(60));
    let ttl_ms = i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX);
    match claim_tick(conn, &key, ttl_ms).await {
        Ok(true) => {
            if let Err(e) = enqueue(ctx).await {
                tracing::warn!(schedule = %name, error = %e, "scheduled enqueue failed; tick skipped");
            }
        }
        Ok(false) => tracing::debug!(schedule = %name, "tick already claimed by another instance"),
        Err(e) => tracing::warn!(schedule = %name, error = %e, "could not claim the tick; it is skipped"),
    }
}

/// `SET key 1 NX PX ttl_ms`: true only for the one caller that creates the key.
async fn claim_tick(conn: &ConnectionManager, key: &str, ttl_ms: i64) -> Result<bool, redis::RedisError> {
    let mut conn = conn.clone(); // ConnectionManager is a cheap clone sharing the multiplexed connection
    let reply: Option<redis::Value> =
        redis::cmd("SET").arg(key).arg(1).arg("NX").arg("PX").arg(ttl_ms).query_async(&mut conn).await?;
    Ok(reply.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redis_url() -> Option<String> {
        std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty())
    }

    #[tokio::test]
    async fn only_one_of_many_concurrent_claims_wins_a_tick() {
        let Some(url) = redis_url() else {
            eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_URL to run the scheduler tests");
            return;
        };
        let conn = Arc::new(redis_connection(&url).await.unwrap());
        let key =
            format!("caravel-test:schedule-claim-race:{}:{}", std::process::id(), Utc::now().timestamp());
        let mut handles = Vec::new();
        for _ in 0..8 {
            let conn = Arc::clone(&conn);
            let key = key.clone();
            handles.push(tokio::spawn(async move { claim_tick(&conn, &key, 60_000).await.unwrap() }));
        }
        let mut wins = 0;
        for h in handles {
            if h.await.unwrap() {
                wins += 1;
            }
        }
        assert_eq!(wins, 1, "exactly one instance may claim a tick");
        // The claim carries the TTL: the lock expires with the tick interval.
        let mut probe = (*conn).clone(); // ConnectionManager itself, not the Arc
        let pttl: i64 = redis::cmd("PTTL").arg(&key).query_async(&mut probe).await.unwrap();
        assert!(pttl > 0 && pttl <= 60_000, "lock TTL must bound the key's life, got {pttl}");
    }
}
