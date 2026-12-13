# ADR-0013: Background tasks with apalis (instead of a Celery clone)

**Status:** Accepted

## Decision
Do not write a task queue. [apalis](https://docs.rs/apalis) is a maintained Rust job system with Redis, PostgreSQL and SQLite
backends, retries, middleware, concurrency control and worker heartbeats. The Rust `celery` crate (Celery-protocol compatible)
was considered and rejected: its last release was in 2023, and protocol compatibility only matters if Python workers must
consume the same queues.

A new crate, **`caravel-tasks`** (the seventh; the six-crate limit applied to the *initial* scope and is lifted here with this
ADR), adds only what is Caravel-specific:

* `TaskContext` (database, Redis URL, queue namespace) with `queue::<T>()` and `enqueue(job)`; one queue per Rust type,
  named `<namespace>:<type>`;
* `caravel worker` and a `Project::run_workers` hook (default: the built-in maintenance jobs; override to add your own apalis
  workers beside them);
* built-in jobs: `PurgeExpiredSessions` (hourly) and `PruneAuditLog` (daily, **only if** `--audit-retention-days` is set, since
  deleting evidence must be opt-in). Pruning records an `audit_pruned` entry **in the same transaction** as the deletion, so entries are never gone without the note. Both are idempotent, so several worker processes
  are harmless. Failed jobs are retried up to three times.
* graceful shutdown on Ctrl-C / SIGTERM through a shared flag.

The underlying functions (`purge_expired_sessions`, `prune_audit_log`) are plain database functions in `caravel-admin`, usable
from cron without Redis.

## Evidence
Real Redis, SQLite and PostgreSQL: a job enqueued **before** any worker exists is processed later (durable); a failing job is
retried and succeeds; namespaces isolate queues; the maintenance worker purges dead sessions and prunes old audit rows, leaves
the log alone without a retention setting, and returns promptly on shutdown; the release binary's `worker` starts and exits 0 on
SIGTERM.

## Cautions
* Treat delivery as **at least once** and make your jobs idempotent (apalis re-queues work of dead workers).
* apalis injects shared state by *type*: two `Arc<AtomicUsize>` data values collide. Wrap them in distinct types.
* `--audit-retention-days` and the session idle timeout used by the purge job must agree with `AdminConfig` (defaults match).
* Redis connections are plaintext (see ADR-0012). There is no job UI yet; the cron-expression scheduler arrived with
  ADR-0023 (M4-21): declare schedules via `Project::schedules()`, one enqueue per tick across instances.
