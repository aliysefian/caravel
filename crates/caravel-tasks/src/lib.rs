//! Background jobs for Caravel.
//!
//! This crate is deliberately thin. The queue, workers, retries and middleware are
//! [apalis](https://docs.rs/apalis) (re-exported below, with its Redis backend), which already does what a
//! Celery-style system does. Caravel adds only what is specific to it:
//!
//! * [`TaskContext`]: what a worker process knows (database, Redis URL, queue namespace);
//! * `caravel worker` (in `caravel-cli`), which runs a project's workers the way `celery worker` does;
//! * built-in maintenance jobs ([`maintenance`]): purge dead admin sessions, prune old audit entries;
//! * declared cron schedules ([`scheduler`], ADR-0023): one enqueue per tick across all worker instances;
//! * the read-only jobs dashboard API ([`jobs`], ADR-0023), merged into the admin with
//!   [`AdminSite::merge_api`](caravel_admin::AdminSite::merge_api).
//!
//! A project's own jobs are plain apalis: a serde type, an `async fn` handler, a worker.

pub use apalis;
pub use apalis_redis;

mod cron;
pub mod jobs;
mod maintenance;
mod scheduler;

use std::future::Future;

use apalis::prelude::TaskSink;
use apalis_redis::{Config, RedisStorage};
use sea_orm::DatabaseConnection;
use serde::{Serialize, de::DeserializeOwned};
use tokio::sync::watch;

pub use cron::{CronError, CronExpr};
pub use maintenance::{MaintenanceOptions, PruneAuditLog, PurgeExpiredSessions, run_maintenance};
pub use scheduler::{DeclaredSchedule, ScheduleEnqueue, run_scheduler};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TaskError {
    #[error("redis: {0}")]
    Redis(String),
    #[error("could not enqueue task: {0}")]
    Enqueue(String),
    #[error("worker failed: {0}")]
    Worker(String),
    #[error("schedule {name:?}: {reason}")]
    Schedule { name: String, reason: String },
}

/// Everything a worker process needs to know.
#[derive(Clone)]
pub struct TaskContext {
    pub db: DatabaseConnection,
    pub redis_url: String,
    /// Prefix for queue names, so applications (and test runs) sharing a Redis never see each other's jobs.
    /// Defaults to `caravel`.
    pub namespace: String,
}

/// What `caravel worker` hands to a project's [`run_workers`](https://docs.rs/caravel-cli) hook.
#[derive(Clone)]
pub struct WorkerRuntime {
    pub ctx: TaskContext,
    /// Options for the built-in maintenance jobs, already filled from the command line.
    pub maintenance: MaintenanceOptions,
    /// The project's declared cron schedules (empty unless [`Project::schedules`](https://docs.rs/caravel-cli)
    /// declares any). They run under the same one-enqueue-per-tick guarantee as the maintenance jobs.
    pub schedules: Vec<DeclaredSchedule>,
    /// Fires on Ctrl-C / SIGTERM; workers must stop when it does.
    pub shutdown: Shutdown,
}

impl WorkerRuntime {
    /// Run just the built-in maintenance workers (what a project gets by default).
    pub async fn run_maintenance(&self) -> Result<(), TaskError> {
        run_maintenance(&self.ctx, self.maintenance.clone(), self.shutdown.clone()).await
    }

    /// Run the project's declared cron schedules. With no schedules declared this returns
    /// immediately without touching Redis.
    pub async fn run_schedules(&self) -> Result<(), TaskError> {
        run_scheduler(&self.ctx, self.schedules.clone(), self.shutdown.clone()).await
    }
}

/// Concrete storage type for a queue of `T` jobs.
pub type Queue<T> = RedisStorage<T, apalis_redis::ConnectionManager>;

impl TaskContext {
    pub fn new(db: DatabaseConnection, redis_url: impl Into<String>) -> Self {
        Self { db, redis_url: redis_url.into(), namespace: "caravel".to_owned() }
    }

    #[must_use]
    pub fn with_namespace(mut self, namespace: impl Into<String>) -> Self {
        self.namespace = namespace.into();
        self
    }

    /// The Redis-backed queue for jobs of type `T`. One queue per Rust type, named
    /// `<namespace>:<type name>`. Use the returned storage both to `push` jobs and as a worker's backend.
    pub async fn queue<T>(&self) -> Result<Queue<T>, TaskError>
    where
        T: Serialize + DeserializeOwned + Send + Sync + Unpin + 'static,
    {
        let conn = apalis_redis::connect(self.redis_url.as_str())
            .await
            .map_err(|e| TaskError::Redis(e.to_string()))?;
        let queue = format!("{}:{}", self.namespace, std::any::type_name::<T>());
        Ok(RedisStorage::new(conn).with_config(Config::default().queue(queue)))
    }

    /// Push one job. For many pushes, keep the [`Queue`] from [`TaskContext::queue`] and reuse it.
    ///
    /// Stamps the job's metadata with `enqueued_at` (Unix seconds), which the planned jobs dashboard (M4-22) will use to show a run's duration. Jobs
    /// jobs dashboard show a run's duration. Jobs pushed straight through apalis (bypassing
    /// this method) carry no stamp and show no duration.
    pub async fn enqueue<T>(&self, job: T) -> Result<(), TaskError>
    where
        T: Serialize + DeserializeOwned + Send + Sync + Unpin + 'static,
    {
        let mut queue = self.queue::<T>().await?;
        let mut metadata = apalis::prelude::MetadataStore::new();
        // Never fails for a `String` value (only duplicate keys do, and this is a fresh store).
        let _ = metadata.insert("enqueued_at", caravel_admin::auth::now().to_string());
        let task = apalis::prelude::TaskBuilder::new(job).with_metadata(metadata).build();
        queue.push_task(task).await.map_err(|e| TaskError::Enqueue(e.to_string()))
    }
}

/// A cooperative shutdown flag shared by a process's workers and schedulers.
pub type Shutdown = watch::Receiver<bool>;

/// Resolves once shutdown has been requested.
pub async fn wait_for_shutdown(mut rx: Shutdown) {
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// A [`Shutdown`] that fires on Ctrl-C / SIGTERM.
pub fn shutdown_on_signal() -> Shutdown {
    let (tx, rx) = watch::channel(false);
    tokio::spawn(async move {
        wait_for_termination().await;
        let _ = tx.send(true);
    });
    rx
}

async fn wait_for_termination() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { () = ctrl_c => {}, () = term => {} }
}

/// Run a worker future to completion, mapping its error type.
pub(crate) async fn run<F, E>(name: &str, fut: F) -> Result<(), TaskError>
where
    F: Future<Output = Result<(), E>>,
    E: std::fmt::Display,
{
    fut.await.map_err(|e| TaskError::Worker(format!("{name}: {e}")))
}
