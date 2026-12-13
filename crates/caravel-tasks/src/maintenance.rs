//! Built-in housekeeping jobs for the admin, run by `caravel worker`.

use std::time::Duration;

use apalis::layers::retry::RetryPolicy;
use apalis::prelude::*;
use caravel_admin::{prune_audit_log, purge_expired_sessions};
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};

use crate::{DeclaredSchedule, Shutdown, TaskContext, TaskError, run, run_scheduler, wait_for_shutdown};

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
    /// Cron expression (UTC) for the session-purge schedule. Default: hourly.
    pub purge_sessions_cron: String,
    /// Cron expression (UTC) for the audit-prune schedule. Default: daily at midnight.
    pub prune_audit_cron: String,
}

impl Default for MaintenanceOptions {
    fn default() -> Self {
        Self {
            session_idle_timeout: Duration::from_secs(2 * 60 * 60),
            audit_retention_days: None,
            purge_sessions_cron: "0 * * * *".into(),
            prune_audit_cron: "0 0 * * *".into(),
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

/// Run the maintenance workers and the cron schedules that feed them, until `shutdown` fires.
///
/// The built-in jobs run on the same declared-cron mechanism as application schedules (ADR-0023):
/// `purge_sessions_cron` (default hourly) feeds [`PurgeExpiredSessions`], and — only when
/// `audit_retention_days` is set — `prune_audit_cron` (default daily) feeds [`PruneAuditLog`].
/// Across all worker instances exactly one enqueue happens per tick (Redis lock); delivery stays
/// at-least-once, so the jobs must be idempotent (they are). Failed jobs are retried three times.
/// Invalid cron expressions are a startup error.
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

    let mut schedules =
        vec![DeclaredSchedule::job("purge-sessions", &opts.purge_sessions_cron, PurgeExpiredSessions)];
    if let Some(days) = opts.audit_retention_days {
        schedules.push(DeclaredSchedule::job(
            "prune-audit",
            &opts.prune_audit_cron,
            PruneAuditLog { older_than_days: days },
        ));
    }

    // Each worker gets its own clone of the shutdown flag as its stop signal.
    let stop = |rx: Shutdown| async move {
        wait_for_shutdown(rx).await;
        Ok::<(), std::io::Error>(())
    };
    tokio::try_join!(
        run("purge-sessions", purge_worker.run_until(stop(shutdown.clone()))),
        run("prune-audit", prune_worker.run_until(stop(shutdown.clone()))),
        run_scheduler(ctx, schedules, shutdown),
    )?;
    Ok(())
}
