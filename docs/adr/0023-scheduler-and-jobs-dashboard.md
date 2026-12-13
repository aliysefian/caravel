# ADR-0023: Cron-style schedules and a jobs dashboard

**Status:** Accepted (2026-12-13). Gates tasks M4-20…M4-22 in [docs/tasks.md](../tasks.md).

## Context

ADR-0013 added `caravel-tasks` (apalis on Redis): durable, retried, at-least-once jobs, with two built-in periodic jobs
(session purge, audit pruning) driven by a fixed interval inside the worker, and `Project::run_workers` for application
jobs. Two gaps are recorded in known issues: no cron-expression scheduler for application jobs and no operator view of
what the workers are doing. Operators today read logs.

## Decision

### Schedules are declared in code

```rust
fn schedules() -> Vec<DeclaredSchedule> {
    vec![DeclaredSchedule::job("post-digest", "0 3 * * *", PostDigest::default())]
}
```

(`Project::schedules`, default empty; `caravel worker` runs them beside the maintenance jobs.)

Schedules are values owned by the application (no database-stored cron, no editing in the UI — consistent with "explicit
registration, no global registries"). Expressions are standard five-field cron in UTC, parsed at startup; an invalid
expression is a startup error, never a runtime one. The built-in purge/prune jobs move onto the same mechanism.

### One enqueue per tick, across instances

Every worker instance runs the scheduler, but only the holder of a Redis lock (`SET NX PX`, keyed by schedule name and
tick) enqueues the job; the others skip. The lock TTL is the tick interval, so a crashed leader costs at most one tick.
Missed ticks (all workers down) are **not** replayed: catch-up semantics are the job's business and are documented as
such. Delivery stays at-least-once, exactly as ADR-0013 states.

### A read-only dashboard, with two audited mutations

`caravel-tasks` already depends on `caravel-admin`, so it can mount a router under `/admin/api/jobs/` guarded by the
admin's `Authed` extractor (superusers only in the first version): queue depth per namespace, the last N runs with
status, duration and error text (truncated, never containing request bodies), and the declared schedules with their next
tick. Two mutations, `retry` and `cancel`, require `If-Match` on the run's version, write an audit row and are rate-limited.
The React admin gets a *Jobs* page that renders this; nothing model-specific is added to the UI.

## Alternatives considered

* **Cron on the host calling the CLI.** Already possible (ADR-0013) and stays supported, but gives no single-enqueuer
  guarantee across instances and no dashboard.
* **Database-stored schedules editable in the UI.** Rejected: a privileged write path that executes code on a schedule
  is exactly the surface the framework avoids; declaration in code is reviewable and versioned.
* **A separate dashboard binary / third-party UI.** Rejected: operators already authenticate to the admin; a second
  authentication surface is a second attack surface.

## Consequences

* No new external dependency: the tick loop and the five-field parser are in-crate
  (`crates/caravel-tasks/src/{cron,scheduler}.rs`); the lock, not the loop, is the hard part.
  Tests need a real Redis; they `SKIPPED` without one, which CI fails on.
* New client input (`retry`/`cancel`, job ids) and a new privileged read surface → hostile cases and the 401/403/404
  matrix on both databases.
* Known issues loses the "no scheduler, no dashboard" lines; `docs/production.md` gains a section.
