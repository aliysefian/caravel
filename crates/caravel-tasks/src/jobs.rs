//! Background-jobs dashboard API (ADR-0023, task M4-22).
//!
//! Mounted under the admin with [`AdminSite::merge_api`](caravel_admin::AdminSite::merge_api):
//!
//! * `GET /admin/api/jobs`: queue depth per queue in this application's namespace, the workers
//!   registered on each, and the declared schedules with their next tick;
//! * `GET /admin/api/jobs/runs?queue=…&status=…&page=…`: recent runs of one queue;
//! * `POST /admin/api/jobs/retry` and `DELETE /admin/api/jobs/runs?queue=…&task_id=…`:
//!   revive a dead run or cancel a pending/scheduled one. Both are superuser-only, need an
//!   `If-Match` header carrying the run's `version` token (428 without, 412 when the run
//!   changed underneath the client or is not in the state the mutation allows), and write an
//!   audit row. Mutations are rate-limited per user.
//!
//! Superusers only. Job payloads are never returned (they may hold personal data); a failed
//! run's error text is truncated.
//!
//! The reads and writes go straight to the Redis keys apalis-redis 1.x maintains (`<queue>:active`,
//! `:done`, `:dead`, `:scheduled`, `:inflight:<worker>`, `:meta:<id>`), because apalis has no
//! typed read or mutate API for what the dashboard needs. They are covered by tests against a
//! real Redis, so a layout change in an apalis upgrade fails the suite instead of silently
//! emptying the page. Queues appear once a worker has registered on them; a queue nobody ever
//! started a worker for is not listed.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use caravel_admin::{AdminConfig, AdminState, Authed, audit, if_match};
use caravel_http::{ApiError, ApiJson, RateLimit, RateLimiter, RedisRateLimiter};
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
/// Longest accepted task id, in characters. apalis ids are opaque; this only has to admit the
/// ones apalis generates while refusing anything that could name another Redis key.
const TASK_ID_MAX: usize = 64;
/// Mutations allowed per user per [`MUTATION_WINDOW`].
pub const MUTATIONS_PER_WINDOW: usize = 60;
/// The rate-limit window for mutations.
pub const MUTATION_WINDOW: Duration = Duration::from_secs(15 * 60);

/// Retry: revive a run from the dead set, atomically.
///
/// KEYS: 1 dead set (may be a legacy plain set), 2 active list, 3 signal list, 4 meta hash.
/// ARGV: 1 expected version (hex), 2 now, 3 task id.
/// Returns `OK`, `STALE` (version mismatch), `WRONG_STATE` (not dead) or `MISSING` (no metadata).
const RETRY_LUA: &str = r#"
if redis.call('EXISTS', KEYS[4]) == 0 then
    return 'MISSING'
end

-- The client's view of the run must still match, checked in the same atomic step
-- as the mutation itself.
local status = redis.call('HGET', KEYS[4], 'status') or ''
local attempts = redis.call('HGET', KEYS[4], 'attempts') or ''
local done_at = redis.call('HGET', KEYS[4], 'done_at') or ''
local canonical = status .. '|' .. attempts .. '|' .. done_at
local version = ''
for i = 1, #canonical do
    version = version .. string.format('%02x', string.byte(canonical, i))
end
if version ~= ARGV[1] then
    return 'STALE'
end

-- Retry is only possible from the dead set. Older deployments stored it as a
-- plain set, so handle whichever shape the key has (as handle_results.lua does).
local dead_type = redis.call('TYPE', KEYS[1])
if type(dead_type) == 'table' then
    dead_type = dead_type['ok']
end
local dead = 0
if dead_type == 'zset' then
    if redis.call('ZSCORE', KEYS[1], ARGV[3]) then
        dead = 1
    end
elseif dead_type == 'set' then
    dead = redis.call('SISMEMBER', KEYS[1], ARGV[3])
end
if dead == 0 then
    return 'WRONG_STATE'
end

-- Back to a freshly enqueued run, as batch_push.lua stores it at enqueue time.
redis.call('HSET', KEYS[4], 'status', 'Pending', 'attempts', '0', 'enqueued_at', ARGV[2])
redis.call('HDEL', KEYS[4], 'done_at', 'result', 'locked_at', 'locked_by')
if dead_type == 'zset' then
    redis.call('ZREM', KEYS[1], ARGV[3])
else
    redis.call('SREM', KEYS[1], ARGV[3])
end
redis.call('RPUSH', KEYS[2], ARGV[3])
redis.call('DEL', KEYS[3])
redis.call('LPUSH', KEYS[3], '1')
return 'OK'
"#;

/// Cancel: pull a run out of the active list or the scheduled set and file it with the
/// dead runs, atomically.
///
/// KEYS: 1 active list, 2 scheduled set, 3 dead set (may be a legacy plain set), 4 meta hash.
/// ARGV: 1 expected version (hex), 2 now, 3 task id.
/// Returns `OK`, `STALE` (version mismatch), `WRONG_STATE` (not pending/scheduled) or `MISSING`.
const CANCEL_LUA: &str = r#"
if redis.call('EXISTS', KEYS[4]) == 0 then
    return 'MISSING'
end

-- The client's view of the run must still match, checked in the same atomic step
-- as the mutation itself.
local status = redis.call('HGET', KEYS[4], 'status') or ''
local attempts = redis.call('HGET', KEYS[4], 'attempts') or ''
local done_at = redis.call('HGET', KEYS[4], 'done_at') or ''
local canonical = status .. '|' .. attempts .. '|' .. done_at
local version = ''
for i = 1, #canonical do
    version = version .. string.format('%02x', string.byte(canonical, i))
end
if version ~= ARGV[1] then
    return 'STALE'
end

-- Only a pending (active list) or scheduled run can be cancelled; the membership
-- removal doubles as the state check.
local from_active = redis.call('LREM', KEYS[1], 1, ARGV[3])
local from_scheduled = redis.call('ZREM', KEYS[2], ARGV[3])
if from_active == 0 and from_scheduled == 0 then
    return 'WRONG_STATE'
end

-- Mark the run killed and file it with the dead runs, where retry can revive it.
redis.call('HSET', KEYS[4], 'status', 'Killed', 'done_at', ARGV[2])
local dead_type = redis.call('TYPE', KEYS[3])
if type(dead_type) == 'table' then
    dead_type = dead_type['ok']
end
if dead_type == 'none' or dead_type == 'zset' then
    redis.call('ZADD', KEYS[3], ARGV[2], ARGV[3])
elseif dead_type == 'set' then
    redis.call('SADD', KEYS[3], ARGV[3])
else
    error('Unsupported data type for the dead jobs set: ' .. dead_type)
end
return 'OK'
"#;

struct JobsState {
    redis_url: String,
    namespace: String,
    schedules: Vec<DeclaredSchedule>,
    conn: OnceCell<ConnectionManager>,
    mutation_limiter: Arc<dyn RateLimit>,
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

/// Per-user budget for the mutation endpoints, shared through Redis when configured and
/// per-process otherwise (the same trade-off as the admin's login limiters).
fn mutation_limiter(config: &AdminConfig) -> Arc<dyn RateLimit> {
    if let Some(url) = &config.redis_url {
        match RedisRateLimiter::new(
            url,
            format!("{}:job-mutations", config.redis_prefix),
            MUTATIONS_PER_WINDOW,
            MUTATION_WINDOW,
        ) {
            Ok(l) => return Arc::new(l),
            Err(e) => {
                tracing::error!(error = %e, "invalid redis_url; job mutation rate limits stay per-process")
            }
        }
    }
    Arc::new(RateLimiter::new(MUTATIONS_PER_WINDOW, MUTATION_WINDOW))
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
        mutation_limiter: mutation_limiter(config),
    });
    Router::new()
        .route("/admin/api/jobs", get(overview))
        .route("/admin/api/jobs/runs", get(runs).delete(cancel))
        .route("/admin/api/jobs/retry", post(retry))
        .layer(Extension(state))
}

fn superuser(auth: &Authed) -> Result<(), ApiError> {
    if auth.perms.is_superuser() {
        Ok(())
    } else {
        Err(ApiError::Forbidden("Only superusers can view background jobs."))
    }
}

/// What both mutations share: the superuser guard, the per-user rate limit, the task-id
/// allowlist and the queue allowlist (a queue only exists once a worker registered on it).
async fn mutation_guard(
    jobs: &JobsState,
    auth: &Authed,
    queue: &str,
    task_id: &str,
) -> Result<ConnectionManager, ApiError> {
    superuser(auth)?;
    jobs.mutation_limiter
        .check(&format!("{}:{}", jobs.namespace, auth.user.id))
        .await
        .map_err(|retry| ApiError::TooManyRequests { retry_after_secs: retry.as_secs().max(1) })?;
    if !valid_task_id(task_id) {
        return Err(ApiError::BadRequest(format!(
            "task_id must be 1 to {TASK_ID_MAX} characters of [A-Za-z0-9_-]."
        )));
    }
    let mut conn = jobs.conn().await?;
    // Only queues this application's workers registered: the parameter never names a Redis key.
    if !namespaced_queues(jobs, &mut conn).await?.iter().any(|q| q == queue) {
        return Err(ApiError::NotFound);
    }
    Ok(conn)
}

/// apalis task ids are opaque, but a client-controlled id must not be able to name another
/// Redis key or a glob pattern; only the shape apalis itself generates is accepted.
fn valid_task_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= TASK_ID_MAX
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The run's `If-Match` token: hex of the canonical state string `status|attempts|done_at`
/// (a missing field counts as empty). The mutation scripts recompute it from the live meta
/// hash in the same atomic step as the write, so a run that changed underneath the client
/// fails with 412 instead of being mutated twice.
fn hex_version(meta: &HashMap<String, String>) -> String {
    let canonical = format!(
        "{}|{}|{}",
        meta.get("status").map_or("", String::as_str),
        meta.get("attempts").map_or("", String::as_str),
        meta.get("done_at").map_or("", String::as_str),
    );
    canonical.bytes().map(|b| format!("{b:02x}")).collect()
}

/// Audit a mutation after the Redis write succeeded (best effort; Redis and the database
/// share no transaction).
async fn audit_mutation(state: &AdminState, auth: &Authed, event: &str, queue: &str, task_id: &str) {
    audit::record(
        &state.db,
        audit::Actor { user_id: Some(auth.user.id), username: &auth.user.username },
        event,
        None,
        None,
        Some(serde_json::json!({ "queue": queue, "task_id": task_id })),
    )
    .await;
}

/// `POST /admin/api/jobs/retry`: revive a dead run. Only dead membership is retriable;
/// anything else is a 412 state conflict.
async fn retry(
    State(state): State<AdminState>,
    Extension(jobs): Extension<Arc<JobsState>>,
    auth: Authed,
    headers: HeaderMap,
    ApiJson(body): ApiJson<RetryBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut conn = mutation_guard(&jobs, &auth, &body.queue, &body.task_id).await?;
    let expected = if_match(&headers)?;
    let now = caravel_admin::auth::now();
    let outcome: String = redis::Script::new(RETRY_LUA)
        .key(format!("{}:dead", body.queue))
        .key(format!("{}:active", body.queue))
        .key(format!("{}:signal", body.queue))
        .key(format!("{}:meta:{}", body.queue, body.task_id))
        .arg(&expected)
        .arg(now)
        .arg(&body.task_id)
        .invoke_async(&mut conn)
        .await
        .map_err(|e| internal("retrying a job", e))?;
    match outcome.as_str() {
        "OK" => {}
        "MISSING" => return Err(ApiError::NotFound),
        "STALE" | "WRONG_STATE" => return Err(ApiError::PreconditionFailed),
        other => return Err(internal("unexpected retry outcome", other)),
    }
    audit_mutation(&state, &auth, "job_retry", &body.queue, &body.task_id).await;
    Ok(Json(serde_json::json!({ "queue": body.queue, "task_id": body.task_id, "status": "Pending" })))
}

/// `DELETE /admin/api/jobs/runs?queue=…&task_id=…`: cancel a pending or scheduled run.
/// It is filed with the dead runs (status `Killed`), where retry can revive it.
async fn cancel(
    State(state): State<AdminState>,
    Extension(jobs): Extension<Arc<JobsState>>,
    auth: Authed,
    headers: HeaderMap,
    Query(q): Query<CancelQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut conn = mutation_guard(&jobs, &auth, &q.queue, &q.task_id).await?;
    let expected = if_match(&headers)?;
    let now = caravel_admin::auth::now();
    let outcome: String = redis::Script::new(CANCEL_LUA)
        .key(format!("{}:active", q.queue))
        .key(format!("{}:scheduled", q.queue))
        .key(format!("{}:dead", q.queue))
        .key(format!("{}:meta:{}", q.queue, q.task_id))
        .arg(&expected)
        .arg(now)
        .arg(&q.task_id)
        .invoke_async(&mut conn)
        .await
        .map_err(|e| internal("cancelling a job", e))?;
    match outcome.as_str() {
        "OK" => {}
        "MISSING" => return Err(ApiError::NotFound),
        "STALE" | "WRONG_STATE" => return Err(ApiError::PreconditionFailed),
        other => return Err(internal("unexpected cancel outcome", other)),
    }
    audit_mutation(&state, &auth, "job_cancel", &q.queue, &q.task_id).await;
    Ok(Json(serde_json::json!({ "queue": q.queue, "task_id": q.task_id, "status": "Killed" })))
}

#[derive(Deserialize)]
struct RetryBody {
    queue: String,
    task_id: String,
}

#[derive(Deserialize)]
struct CancelQuery {
    queue: String,
    task_id: String,
}

#[derive(Serialize)]
struct QueueSummary {
    name: String,
    /// Jobs waiting to run: the scheduled depth plus anything staged in the active list.
    pending: u64,
    running: u64,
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

/// Worker names registered on a queue (the `{queue}:workers` sorted set).
async fn registered_workers(conn: &mut ConnectionManager, queue: &str) -> Result<Vec<String>, ApiError> {
    redis::cmd("ZRANGE")
        .arg(format!("{queue}:workers"))
        .arg(0)
        .arg(-1)
        .query_async(conn)
        .await
        .map_err(|e| internal("listing workers", e))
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
        let workers = registered_workers(&mut conn, &name).await?;
        // apalis keeps running tasks in per-worker sets `{queue}:inflight:<worker>`; there is
        // no shared `{queue}:inflight` key, so the count is the sum over registered workers.
        let mut running = 0;
        for worker in &workers {
            running += count(&mut conn, "SCARD", &format!("{name}:inflight:{worker}")).await?;
        }
        queues.push(QueueSummary {
            // apalis files every pushed job in the scheduled set (run_at >= now); the active
            // list is transient staging. Jobs waiting to run are the union of the two.
            pending: count(&mut conn, "LLEN", &format!("{name}:active")).await?
                + count(&mut conn, "ZCARD", &format!("{name}:scheduled")).await?,
            running,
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
}

impl RunStatus {
    fn source(self) -> Source {
        match self {
            Self::Done => Source::Sorted("done"),
            Self::Failed => Source::Sorted("dead"),
            Self::Pending => Source::Pending,
            Self::Running => Source::Inflight,
        }
    }
}

/// Where a run status lives in Redis. apalis routes every pushed job through the `scheduled`
/// sorted set (its push path stamps `run_at >= now`, and `batch_push.lua` files anything with a
/// positive schedule time there); the `active` list is transient staging the fetch path drains in
/// the same breath it fills. "Pending" therefore means the union of the two: enqueued but not yet
/// running. A failed run awaiting its retry backoff is pending as well — apalis keeps it in
/// `scheduled` exactly like a first-timer; the per-run `attempts` count is what tells them apart,
/// so there is no separate "retrying" queue position to show.
#[derive(Clone, Copy)]
enum Source {
    /// One sorted set keyed `{queue}:{suffix}`, highest score first.
    Sorted(&'static str),
    /// The `active` list unioned with the `scheduled` set: every job waiting to run.
    Pending,
    /// One set per registered worker (`{queue}:inflight:<worker>`), unioned here.
    Inflight,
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
    /// The `If-Match` token for mutations on this run: hex of `status|attempts|done_at`.
    version: String,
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

    let start = (q.page - 1) * PAGE_SIZE;
    let stop = start + PAGE_SIZE - 1;
    let ids: Vec<String> = match q.status.source() {
        Source::Sorted(suffix) => {
            let key = format!("{}:{suffix}", q.queue);
            redis::cmd("ZREVRANGE").arg(&key).arg(start).arg(stop).query_async(&mut conn).await
        }
        Source::Pending => {
            // Both keys mean "waiting to run": union them, newest id first (ULIDs sort
            // chronologically) and page in memory, as the inflight union does.
            let mut all: Vec<String> = redis::cmd("LRANGE")
                .arg(format!("{}:active", q.queue))
                .arg(0)
                .arg(-1)
                .query_async(&mut conn)
                .await
                .map_err(|e| internal("listing runs", e))?;
            let scheduled: Vec<String> = redis::cmd("ZREVRANGE")
                .arg(format!("{}:scheduled", q.queue))
                .arg(0)
                .arg(-1)
                .query_async(&mut conn)
                .await
                .map_err(|e| internal("listing runs", e))?;
            all.extend(scheduled);
            all.sort_unstable_by(|a, b| b.cmp(a));
            all.dedup();
            Ok(all.into_iter().skip(start).take(PAGE_SIZE).collect())
        }
        Source::Inflight => {
            let mut all = Vec::new();
            for worker in registered_workers(&mut conn, &q.queue).await? {
                let mut members: Vec<String> = redis::cmd("SMEMBERS")
                    .arg(format!("{}:inflight:{worker}", q.queue))
                    .query_async(&mut conn)
                    .await
                    .map_err(|e| internal("listing runs", e))?;
                all.append(&mut members);
            }
            all.sort();
            all.dedup();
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
        version: hex_version(meta),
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

    #[test]
    fn task_ids_are_allowlisted() {
        assert!(valid_task_id("abc123"));
        assert!(valid_task_id("with-dash_and_underscore"));
        assert!(valid_task_id(&"a".repeat(TASK_ID_MAX)));
        assert!(!valid_task_id(""));
        assert!(!valid_task_id(&"a".repeat(TASK_ID_MAX + 1)));
        assert!(!valid_task_id("has space"));
        assert!(!valid_task_id("has:colon"));
        assert!(!valid_task_id("has*glob"));
        assert!(!valid_task_id("has?question"));
    }

    #[test]
    fn version_is_hex_of_the_canonical_state_string() {
        let mut meta = HashMap::new();
        meta.insert("status".to_owned(), "Failed".to_owned());
        meta.insert("attempts".to_owned(), "3".to_owned());
        meta.insert("done_at".to_owned(), "1700000000".to_owned());
        // "Failed|3|1700000000" in hex: 19 bytes, so 38 hex digits.
        assert_eq!(hex_version(&meta), "4661696c65647c337c31373030303030303030");
        // Missing fields count as empty: "||" is 0x7c 0x7c.
        assert_eq!(hex_version(&HashMap::new()), "7c7c");
    }
}
