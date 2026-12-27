# Production setup: PostgreSQL, Redis and workers

SQLite is fine for one machine. Use this page when you want a networked database, several application instances, or
background jobs. Everything here is optional and independent: you can add PostgreSQL without Redis, or Redis without PostgreSQL.

| You want | You add |
|---|---|
| a real database server, concurrent writers, backups with your usual tooling | **PostgreSQL** |
| more than one instance behind a load balancer, with a single login-attempt budget | **Redis** (shared rate limiter) |
| housekeeping (dead sessions, audit retention) and your own background jobs | **Redis** + a **worker** process |

## PostgreSQL

Point `DATABASE_URL` at it. The backend is chosen from the URL, with no code change and no rebuild:

```bash
export DATABASE_URL="postgres://caravel:secret@127.0.0.1:5432/myapp"
myapp migrate
myapp createsuperuser --username admin
myapp runserver
```

* Create the (empty) database and a role that owns it first; Caravel does not create databases.
* Migrations are the same files you already have; `check_schema` works on both backends.
* Tested on **PostgreSQL 17**. Other versions probably work and are unverified.
* TLS to the database is whatever your connection string asks for (`?sslmode=…`); nothing is hard-coded.
* Behaviour differences worth knowing: ids can have gaps (a failed insert consumes a sequence value), and
  case-insensitive search of non-ASCII text follows the database locale on PostgreSQL but is ASCII-only on SQLite.

## Redis: one login budget for every instance

Without Redis, the login rate limits live in each process's memory, so *N* instances allow *N* times the attempts.
Give them all the same Redis:

```bash
myapp runserver --redis-url redis://127.0.0.1:6379/0      # or REDIS_URL=...
```

* Only the **login rate limiter** uses Redis for the web server's own needs. Sessions stay in the database, and the framework caches
  nothing in Redis; an application that opts into [`RedisCache`](cache.md) decides what it stores there.
* Keys are prefixed (`caravel` by default; set `AdminConfig::redis_prefix`) and expire with the window.
* If Redis becomes unreachable, logins keep working with a per-process limit and a warning is logged.
* **Redis connections can be TLS.** `rediss://…` verifies the server certificate against the system trust store
  (`SSL_CERT_FILE`/`SSL_CERT_DIR` honoured; the insecure `#insecure` mode is not compiled in). `redis://…` stays plaintext
  for loopback and private networks. Either way, keep Redis on a private network, require a password in the URL
  (`redis://:password@host:6379/0`), and do not expose it to the internet (ADR-0012).

## Background worker

```bash
myapp worker --redis-url redis://127.0.0.1:6379/0 --audit-retention-days 365
```

The worker (a separate process, like `celery worker`) runs:

| Job | Schedule (UTC, cron) | What |
|---|---|---|
| purge expired sessions | `0 * * * *` (hourly) | removes sessions that can no longer authenticate anyone |
| prune audit log | `0 0 * * *` (daily, midnight), **only if** `--audit-retention-days` is set | deletes older entries and writes an `audit_pruned` entry saying how many |

Schedules are five-field cron expressions in UTC (`minute hour day-of-month month day-of-week`; numeric fields only).
Your own schedules are declared in code — `Project::schedules()` returning `DeclaredSchedule::job(name, cron, job)`
(ADR-0023) — and run under the same guarantee: **exactly one enqueue per tick across all worker instances**, via a Redis
lock keyed by schedule name and tick. Missed ticks (every worker down) are **not** replayed; if a job must not miss a
tick, make the job itself catch up. Delivery is at-least-once, so job handlers stay idempotent. Cron is minute-granular:
the first tick after startup is the next minute boundary, not "now".

Run one or several workers; the jobs are idempotent. Stop with `SIGTERM` or Ctrl-C: it finishes cleanly with status 0. A
`worker` refuses to start while migrations are pending. An invalid cron expression is a startup error, never a runtime one.

systemd unit (illustrative; adapt and test):

```ini
[Service]
User=myapp
Environment=DATABASE_URL=postgres://myapp:secret@127.0.0.1:5432/myapp
Environment=REDIS_URL=redis://127.0.0.1:6379/0
ExecStart=/usr/local/bin/myapp worker --audit-retention-days 365
Restart=on-failure
```

### Your own jobs

A job is a serde type plus an `async fn`; the queue, workers and retries are [apalis](https://docs.rs/apalis), re-exported as
`caravel_tasks::apalis`. This is the blog example's job, which is covered by a test against a real Redis
(`examples/blog/tests/jobs.rs`):

```rust
// src/jobs.rs
use caravel_admin::audit::{self, Actor};
use caravel_tasks::apalis::prelude::*;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PostDigest {
    pub requested_by: String,
}

/// Delivery is at least once, so a handler must be safe to run twice.
pub async fn post_digest(job: PostDigest, db: Data<DatabaseConnection>) -> Result<(), BoxDynError> {
    let published = post::Entity::find().filter(post::Column::Published.eq(true)).count(&*db).await?;
    audit::record(&db, Actor { user_id: None, username: "worker" }, "post_digest", Some("posts"), None,
                  Some(serde_json::json!({ "published": published, "requested_by": job.requested_by }))).await;
    Ok(())
}
```

Override `Project::run_workers` to run it next to the built-in maintenance workers:

```rust
// src/lib.rs
use caravel_cli::{TaskError, WorkerRuntime};
use caravel_tasks::apalis::layers::retry::RetryPolicy;
use caravel_tasks::apalis::prelude::*;

impl caravel_cli::Project for Blog {
    // ... type Migrator, admin_site, router ...

    async fn run_workers(rt: WorkerRuntime) -> Result<(), TaskError> {
        let digest = WorkerBuilder::new(format!("blog-post-digest-{}", std::process::id()))
            .backend(rt.ctx.queue::<jobs::PostDigest>().await?)
            .data(rt.ctx.db.clone())
            .retry(RetryPolicy::retries(3))
            .build(jobs::post_digest);
        let stop = rt.shutdown.clone();
        let digest = async move {
            let signal = async {
                caravel_tasks::wait_for_shutdown(stop).await;
                Ok::<(), std::io::Error>(())
            };
            digest.run_until(signal).await.map_err(|e| TaskError::Worker(e.to_string()))
        };
        tokio::try_join!(rt.run_maintenance(), digest)?;
        Ok(())
    }
}
```

Enqueue from anywhere that has a `TaskContext` (database + Redis URL):

```rust
ctx.enqueue(PostDigest { requested_by: "ada".into() }).await?;
```

Things to know:

* Delivery is **at least once**: make handlers idempotent.
* apalis injects shared state by **type**: two `Arc<AtomicUsize>` values collide, so wrap them in distinct types.
* Queues are named `<namespace>:<job type>`; applications sharing a Redis must use different `--queue-namespace` values.
* Schedules are declared in code: `Project::schedules()` returning `DeclaredSchedule::job(name, cron, job)` (five-field
  cron, UTC). Across all worker instances exactly one enqueue happens per tick; missed ticks are not replayed.
* **Jobs dashboard (superusers):** mount it with `site.merge_api(caravel_tasks::jobs::router(&config, schedules))`
  (the blog example does) and start the server with `--redis-url` and the workers' `--queue-namespace`. The admin then has a
  *Jobs* page: per-queue counts (pending, running, done, failed), registered workers, declared schedules with their
  next tick, and recent runs per status with attempts, duration and a truncated error. Job payloads are never shown. It reads
  the Redis keys apalis-redis 1.x keeps (tested against a real Redis, so an apalis upgrade that changes the layout fails the
  suite). A queue is listed once a worker has registered on it. "Pending" counts the jobs waiting to run: apalis files every
  pushed job in the queue's `scheduled` set and the `active` list is transient staging, so pending is their union — a failed run
  awaiting its retry backoff is pending as well; its `attempts` count is what tells the two apart.
* **Job mutations (superusers, M4-22).** `POST /admin/api/jobs/retry` revives a dead run and `DELETE /admin/api/jobs/runs`
  cancels a pending one (files it as `Killed`, still revivable by retry). The UI offers retry on failed runs; cancel is
  API-only for now. Mutations require `If-Match` with the run's `version` token (428/400/412 as everywhere else), are limited
  to 60 per user per 15 minutes (429, shared budget across both endpoints), and write an audit row (`job_retry`/`job_cancel`).

Housekeeping without Redis: `caravel_admin::purge_expired_sessions(db, idle_timeout)` and
`caravel_admin::prune_audit_log(db, days)` are ordinary async functions you can call from cron or a systemd timer.

## Putting it together

```bash
# three processes, one shared database and Redis
myapp runserver --addr 127.0.0.1:8001 --behind-tls-proxy --redis-url "$REDIS_URL"
myapp runserver --addr 127.0.0.1:8002 --behind-tls-proxy --redis-url "$REDIS_URL"
myapp worker    --audit-retention-days 365
```

with a TLS proxy load-balancing the two servers. See [deployment](deployment.md) for the proxy, backups and upgrades.

## API documentation

Every instance serves its API description at `/admin/api/openapi.json` (after sign-in) and an interactive Swagger UI at
`/admin/api/docs/`. See the [API reference](api.md#openapi-and-swagger-ui).
