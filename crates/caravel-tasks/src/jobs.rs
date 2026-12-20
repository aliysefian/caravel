//! Read-only jobs dashboard API (ADR-0023, task M4-22).
//!
//! Mounted under the admin with [`AdminSite::merge_api`](caravel_admin::AdminSite::merge_api):
//!
//! * `GET /admin/api/jobs`: queue depth per queue in this application's namespace, the workers
//!   registered on each, and the declared schedules with their next tick;
//! * `GET /admin/api/jobs/runs?queue=…&status=…&page=…`: recent runs of one queue.
//!
//! Superusers only. Job payloads are never returned (they may hold personal data); a failed
//! run's error text is truncated.
//!
//! The reads go straight to the Redis keys apalis-redis 1.x maintains (`<queue>:active`, `:done`,
//! `:dead`, `:scheduled`, `:inflight`, `:meta:<id>`), because apalis has no typed read API for
//! recency-ordered runs. They are read-only and covered by tests against a real Redis, so a layout
//! change in an apalis upgrade fails the suite instead of silently emptying the page. Queues appear
//! once a worker has registered on them; a queue nobody ever started a worker for is not listed.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Extension, Json, Router};
use caravel_admin::{AdminConfig, AdminState, Authed};
use caravel_http::ApiError;
use chrono::Utc;
use redis::aio::ConnectionManager;
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;

use crate::{CronExpr, DeclaredSchedule};

/// Runs returned per page.
pub const PAGE_SIZE: usize = 25;
/// Pages beyond this are refused, so a client cannot make the server walk a huge list.
pub const MAX_PAGE: usize = 100;
/// Longest error text returned for a failed run, in characters.
const ERROR_MAX_CHARS: usize = 300;
/// apalis-redis keeps the registry of queues (one `<queue>:workers` entry per queue) under this key.
const QUEUES_REGISTRY: &str = "core:apalis:queues:list";

struct JobsState {
    redis_url: String,
    namespace: String,
    schedules: Vec<DeclaredSchedule>,
    conn: OnceCell<ConnectionManager>,
}

impl JobsState {
    async fn conn(&self) -> Result<ConnectionManager, ApiError> {
        self.conn
            .get_or_try_init(|| apalis_redis::connect(self.redis_url.as_str()))
            .await
            .cloned()
            .map_err(|e| internal("connecting to Redis", e))
    }
}

fn internal(what: &str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(%error, "jobs dashboard: {what} failed");
    ApiError::Internal
}

/// The dashboard routes, to pass to [`AdminSite::merge_api`](caravel_admin::AdminSite::merge_api).
///
/// Reads `redis_url` and `queue_namespace` from the admin's configuration; the namespace must be
/// the one the workers use (`caravel worker --queue-namespace`). `schedules` are the project's
/// declared schedules, shown with their next tick. Without a Redis URL there are no jobs to show
/// and the router has no routes (every request is a 404).
pub fn router(config: &AdminConfig, schedules: Vec<DeclaredSchedule>) -> Router<AdminState> {
    let Some(redis_url) = config.redis_url.clone() else {
        return Router::new();
    };
    let state = Arc::new(JobsState {
        redis_url,
        namespace: config.queue_namespace.clone(),
        schedules,
        conn: OnceCell::new(),
    });
    Router::new()
        .route("/admin/api/jobs", get(overview))
        .route("/admin/api/jobs/runs", get(runs))
        .layer(Extension(state))
}

fn superuser(auth: &Authed) -> Result<(), ApiError> {
    if auth.perms.is_superuser() {
        Ok(())
    } else {
        Err(ApiError::Forbidden("Only superusers can view background jobs."))
    }
}

#[derive(Serialize)]
struct QueueSummary {
    name: String,
    pending: u64,
    running: u64,
    retrying: u64,
    done: u64,
    failed: u64,
    workers: Vec<String>,
}

#[derive(Serialize)]
struct ScheduleSummary {
    name: String,
    cron: String,
    next_run: Option<i64>,
}

#[derive(Serialize)]
struct Overview {
    queues: Vec<QueueSummary>,
    schedules: Vec<ScheduleSummary>,
}

/// Queues registered in Redis that belong to this application's namespace.
async fn namespaced_queues(state: &JobsState, conn: &mut ConnectionManager) -> Result<Vec<String>, ApiError> {
    let entries: Vec<String> = redis::cmd("ZRANGE")
        .arg(QUEUES_REGISTRY)
        .arg(0)
        .arg(-1)
        .query_async(conn)
        .await
        .map_err(|e| internal("listing queues", e))?;
    let prefix = format!("{}:", state.namespace);
    let mut names: Vec<String> = entries
        .iter()
        .filter_map(|e| e.strip_suffix(":workers"))
        .filter(|name| name.starts_with(&prefix))
        .map(str::to_owned)
        .collect();
    names.sort();
    names.dedup();
    Ok(names)
}

/// Cardinality of a list, set or sorted set that may not exist; 0 for a missing key.
async fn count(conn: &mut ConnectionManager, command: &str, key: &str) -> Result<u64, ApiError> {
    redis::cmd(command).arg(key).query_async(conn).await.map_err(|e| internal("counting jobs", e))
}

async fn overview(
    State(_): State<AdminState>,
    Extension(state): Extension<Arc<JobsState>>,
    auth: Authed,
) -> Result<Json<Overview>, ApiError> {
    superuser(&auth)?;
    let mut conn = state.conn().await?;
    let mut queues = Vec::new();
    for name in namespaced_queues(&state, &mut conn).await? {
        let workers: Vec<String> = redis::cmd("ZRANGE")
            .arg(format!("{name}:workers"))
            .arg(0)
            .arg(-1)
            .query_async(&mut conn)
            .await
            .map_err(|e| internal("listing workers", e))?;
        queues.push(QueueSummary {
            pending: count(&mut conn, "LLEN", &format!("{name}:active")).await?,
            running: count(&mut conn, "SCARD", &format!("{name}:inflight")).await?,
            retrying: count(&mut conn, "ZCARD", &format!("{name}:scheduled")).await?,
            done: count(&mut conn, "ZCARD", &format!("{name}:done")).await?,
            failed: count(&mut conn, "ZCARD", &format!("{name}:dead")).await?,
            workers,
            name,
        });
    }
    let now = Utc::now();
    let schedules = state
        .schedules
        .iter()
        .map(|s| ScheduleSummary {
            name: s.name.clone(),
            cron: s.cron.clone(),
            next_run: CronExpr::parse(&s.cron).ok().and_then(|c| c.next_after(now)).map(|t| t.timestamp()),
        })
        .collect();
    Ok(Json(Overview { queues, schedules }))
}

#[derive(Deserialize)]
struct RunsQuery {
    queue: String,
    #[serde(default)]
    status: RunStatus,
    #[serde(default = "first_page")]
    page: usize,
}

fn first_page() -> usize {
    1
}

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum RunStatus {
    #[default]
    Done,
    Failed,
    Pending,
    Running,
    Retrying,
}

impl RunStatus {
    /// The Redis key (suffix after the queue name), its type, and whether newest entries are last.
    fn source(self) -> (&'static str, Source) {
        match self {
            Self::Done => ("done", Source::Sorted),
            Self::Failed => ("dead", Source::Sorted),
            Self::Retrying => ("scheduled", Source::Sorted),
            Self::Pending => ("active", Source::List),
            Self::Running => ("inflight", Source::Set),
        }
    }
}

#[derive(Clone, Copy)]
enum Source {
    Sorted,
    List,
    Set,
}

#[derive(Serialize)]
struct Run {
    id: String,
    status: String,
    attempts: Option<u64>,
    enqueued_at: Option<i64>,
    started_at: Option<i64>,
    finished_at: Option<i64>,
    duration_secs: Option<i64>,
    error: Option<String>,
}

#[derive(Serialize)]
struct Runs {
    queue: String,
    page: usize,
    page_size: usize,
    runs: Vec<Run>,
}

async fn runs(
    State(_): State<AdminState>,
    Extension(state): Extension<Arc<JobsState>>,
    auth: Authed,
    Query(q): Query<RunsQuery>,
) -> Result<Json<Runs>, ApiError> {
    superuser(&auth)?;
    if q.page == 0 || q.page > MAX_PAGE {
        return Err(ApiError::BadRequest(format!("page must be between 1 and {MAX_PAGE}.")));
    }
    let mut conn = state.conn().await?;
    // Only queues this application's workers registered: the parameter never names a Redis key.
    if !namespaced_queues(&state, &mut conn).await?.contains(&q.queue) {
        return Err(ApiError::NotFound);
    }

    let (suffix, source) = q.status.source();
    let key = format!("{}:{suffix}", q.queue);
    let start = (q.page - 1) * PAGE_SIZE;
    let stop = start + PAGE_SIZE - 1;
    let ids: Vec<String> = match source {
        Source::Sorted => redis::cmd("ZREVRANGE").arg(&key).arg(start).arg(stop).query_async(&mut conn).await,
        Source::List => redis::cmd("LRANGE").arg(&key).arg(start).arg(stop).query_async(&mut conn).await,
        Source::Set => {
            let mut all: Vec<String> = redis::cmd("SMEMBERS")
                .arg(&key)
                .query_async(&mut conn)
                .await
                .map_err(|e| internal("listing runs", e))?;
            all.sort();
            Ok(all.into_iter().skip(start).take(PAGE_SIZE).collect())
        }
    }
    .map_err(|e| internal("listing runs", e))?;

    let mut runs = Vec::with_capacity(ids.len());
    for id in ids {
        let meta: HashMap<String, String> = redis::cmd("HGETALL")
            .arg(format!("{}:meta:{id}", q.queue))
            .query_async(&mut conn)
            .await
            .map_err(|e| internal("reading run", e))?;
        runs.push(run_from_meta(id, &meta));
    }
    Ok(Json(Runs { queue: q.queue, page: q.page, page_size: PAGE_SIZE, runs }))
}

fn int(meta: &HashMap<String, String>, field: &str) -> Option<i64> {
    meta.get(field).and_then(|v| v.parse().ok())
}

fn run_from_meta(id: String, meta: &HashMap<String, String>) -> Run {
    let started_at = int(meta, "locked_at");
    let finished_at = int(meta, "done_at");
    let enqueued_at = int(meta, "enqueued_at");
    let duration_secs = match (started_at, finished_at) {
        (Some(s), Some(f)) if f >= s => Some(f - s),
        _ => None,
    };
    Run {
        id,
        status: meta.get("status").cloned().unwrap_or_else(|| "Unknown".to_owned()),
        attempts: int(meta, "attempts").and_then(|a| u64::try_from(a).ok()),
        enqueued_at,
        started_at,
        finished_at,
        duration_secs,
        error: meta.get("result").and_then(|r| error_text(r)),
    }
}

/// The error of a failed run: apalis stores the handler's `Result` as JSON (`{"Ok":…}` / `{"Err":"…"}`).
/// Only the `Err` text is returned, truncated; a successful run's output is never exposed.
fn error_text(result: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(result).ok()?;
    let err = value.get("Err")?;
    let text = err.as_str().map_or_else(|| err.to_string(), str::to_owned);
    Some(text.chars().take(ERROR_MAX_CHARS).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_err_text_is_returned_and_it_is_truncated() {
        assert_eq!(error_text(r#"{"Ok":"secret output"}"#), None);
        assert_eq!(error_text("not json"), None);
        assert_eq!(error_text(r#"{"Err":"boom"}"#).as_deref(), Some("boom"));
        let long = format!(r#"{{"Err":"{}"}}"#, "x".repeat(1000));
        assert_eq!(error_text(&long).unwrap().chars().count(), ERROR_MAX_CHARS);
    }
}
