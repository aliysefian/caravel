//! Built-in housekeeping jobs for the admin, run by `caravel worker`.

use std::time::Duration;

use apalis::layers::retry::RetryPolicy;
use apalis::prelude::*;
use caravel_admin::{prune_audit_log, purge_expired_sessions};
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};

use crate::{Shutdown, TaskContext, TaskError, run, wait_for_shutdown};

/// Delete admin sessions that can no longer authenticate anyone.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PurgeExpiredSessions;

/// Delete audit-log entries older than the given age (and record that it happened).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PruneAuditLog {
    pub older_than_days: u32,
}

#[derive(Debug, Clone)]
pub struct MaintenanceOptions {
    /// Must match `AdminConfig::session_idle_timeout`.
    pub session_idle_timeout: Duration,
    /// `None` keeps the audit log forever (the default: deleting evidence is an explicit choice).
    pub audit_retention_days: Option<u32>,
    pub purge_sessions_every: Duration,
    pub prune_audit_every: Duration,
}

impl Default for MaintenanceOptions {
    fn default() -> Self {
        Self {
            session_idle_timeout: Duration::from_secs(2 * 60 * 60),
            audit_retention_days: None,
            purge_sessions_every: Duration::from_secs(60 * 60),
            prune_audit_every: Duration::from_secs(24 * 60 * 60),
        }
    }
}

#[derive(Clone)]
struct IdleTimeout(Duration);

async fn purge_sessions(
    _job: PurgeExpiredSessions,
    db: Data<DatabaseConnection>,
    idle: Data<IdleTimeout>,
) -> Result<(), BoxDynError> {
    let n = purge_expired_sessions(&db, idle.0.0).await?;
    tracing::info!(removed = n, "purged expired admin sessions");
    Ok(())
}

async fn prune_audit(job: PruneAuditLog, db: Data<DatabaseConnection>) -> Result<(), BoxDynError> {
    let n = prune_audit_log(&db, job.older_than_days).await?;
    tracing::info!(removed = n, older_than_days = job.older_than_days, "pruned audit log");
    Ok(())
}

/// Run the maintenance workers and the scheduler that feeds them, until `shutdown` fires.
///
/// Every `purge_sessions_every` a [`PurgeExpiredSessions`] job is enqueued; if `audit_retention_days` is
/// set, a [`PruneAuditLog`] job is enqueued every `prune_audit_every`. The jobs are idempotent, so running
/// several worker processes (each with its own scheduler) is harmless: it only repeats cheap work.
/// Failed jobs are retried up to three times.
pub async fn run_maintenance(
    ctx: &TaskContext,
    opts: MaintenanceOptions,
    shutdown: Shutdown,
) -> Result<(), TaskError> {
    let purge_queue = ctx.queue::<PurgeExpiredSessions>().await?;
    let prune_queue = ctx.queue::<PruneAuditLog>().await?;
    let unique = std::process::id();

    let purge_worker = WorkerBuilder::new(format!("caravel-purge-sessions-{unique}"))
        .backend(purge_queue.clone())
        .data(ctx.db.clone())
        .data(IdleTimeout(opts.session_idle_timeout))
        .retry(RetryPolicy::retries(3))
        .build(purge_sessions);
    let prune_worker = WorkerBuilder::new(format!("caravel-prune-audit-{unique}"))
        .backend(prune_queue.clone())
        .data(ctx.db.clone())
        .retry(RetryPolicy::retries(3))
        .build(prune_audit);

    let sched_shutdown = shutdown.clone();
    let mut purge_push = purge_queue;
    let mut prune_push = prune_queue;
    let retention = opts.audit_retention_days;
    let scheduler = async move {
        let mut purge_tick = tokio::time::interval(opts.purge_sessions_every);
        let mut prune_tick = tokio::time::interval(opts.prune_audit_every);
        let stop = wait_for_shutdown(sched_shutdown);
        tokio::pin!(stop);
        loop {
            tokio::select! {
                () = &mut stop => break,
                _ = purge_tick.tick() => {
                    if let Err(e) = purge_push.push(PurgeExpiredSessions).await {
                        tracing::warn!(error = %e, "could not enqueue session purge");
                    }
                }
                _ = prune_tick.tick() => {
                    if let Some(days) = retention
                        && let Err(e) = prune_push.push(PruneAuditLog { older_than_days: days }).await
                    {
                        tracing::warn!(error = %e, "could not enqueue audit prune");
                    }
                }
            }
        }
        Ok::<(), std::convert::Infallible>(())
    };

    // Each worker gets its own clone of the shutdown flag as its stop signal.
    let stop = |rx: Shutdown| async move {
        wait_for_shutdown(rx).await;
        Ok::<(), std::io::Error>(())
    };
    tokio::try_join!(
        run("purge-sessions", purge_worker.run_until(stop(shutdown.clone()))),
        run("prune-audit", prune_worker.run_until(stop(shutdown.clone()))),
        run("scheduler", scheduler),
    )?;
    Ok(())
}
