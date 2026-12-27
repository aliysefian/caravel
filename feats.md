# Caravel as a framework: comparison and gap list

Status of this document: an **assessment**, written 2026-12-11, updated 2026-12-13. The Caravel column is taken from what is implemented and
tested in this repository ([docs/features.md](docs/features.md)). The other columns are general knowledge of those frameworks,
not measurements; treat the Loco column as approximate. Nothing here is a benchmark claim (see [bench/README.md](bench/README.md)
for the one measured endpoint).

## Where Caravel stands today

Caravel is a model-driven **admin** plus a **REST framework** on top of Axum and SeaORM. It is not yet a full-stack web
framework in the Django/Rails/Laravel sense.

| Area | Django | Rails / Laravel | Loco / plain Axum | Caravel (now) |
|---|---|---|---|---|
| Admin UI | built in | add-ons (ActiveAdmin, Filament) | none | built in; integer or UUID primary keys, explicit relations and permission-aware related selectors |
| ORM / models | own, rich field types, relations | own, rich | SeaORM | SeaORM plus Caravel metadata for dates/times, decimals, enums, UUIDs, JSON and explicit relations |
| Migrations | `makemigrations` diffs models | generators | SeaORM CLI | explicit Rust migrations; `makemigrations` writes reviewable files and never applies them |
| Authentication | users, groups, sessions, password reset | built in | partial | admin accounts, sessions, management UI and password change/reset; no recovery flow or bearer tokens |
| Authorization | per-model and object permissions, groups | policies/gates | hand-written | per-model `view/add/change/delete`, superusers, groups (CLI and admin UI); row-level `RowPolicy` on both surfaces; REST query scoping and object-level hooks |
| REST API | DRF (add-on) | API resources | hand-written | `caravel-rest`: DTOs, generic views, ViewSets, actions, pagination/filter/order/search, Problem Details, OpenAPI 3.1 + Swagger UI |
| Templates and forms | yes | yes | partial | none (ADR-0024 proposed) |
| Background jobs | Celery (add-on) | Sidekiq / queues | partial | apalis (Redis) with `worker`; no scheduler or dashboard (ADR-0023 proposed) |
| Caching, email, i18n, static files, signals | yes | yes | partial | none |
| Testing support | test client, fixtures | factories, helpers | partial | real-database `TestDatabase` (SQLite and PostgreSQL); no fixtures or factories |
| Scaffolding / CLI | `startproject`, `startapp`, `manage.py` | generators, artisan | generators | `new`, `startapp`, `makemigrations`, `migrate`, `runserver`, users/grants, `worker`, `openapi export` |
| Deployment | WSGI/ASGI + process manager | similar | single binary | single self-contained binary, no Node at runtime |
| Performance | modest | modest | high | one anonymous list endpoint measured: ~2 % below raw Axum, ~38 % above DRF with equal DB parallelism |
| Ecosystem, maturity | huge, mature | huge, mature | small | pre-alpha, not on crates.io, no releases (ADR-0022 proposed) |

## What is needed, most important first

1. **M3 is complete**, including groups and the row-level permission hook (ADR-0020). Small follow-ups remain (group
   management in the UI, a request-context create hook for ownership, nested relation writes) and are tracked as
   M4-30…M4-32 in [docs/tasks.md](docs/tasks.md). **A green CI run on GitHub is the one open M2 item**: the workflow file
   was unparsable from 2026-12-09 to 2026-12-13, so nothing since the REST release has run there (fixed in the tree).
2. **Authentication beyond the admin.** User-facing accounts (`is_staff`), optional TOTP, recovery, and bearer/API-key
   tokens for REST (the `Authenticator` trait is the extension point). This needs a ninth crate; [ADR-0021](docs/adr/0021-auth-crate.md)
   is written and awaits approval (AGENTS.md).
3. **Migration ergonomics beyond the first generator.** `makemigrations` now writes reviewable files from model/schema
   differences and keeps destructive changes behind a non-runnable guard. Rename detection, defaults, backfills and
   foreign-key cycles intentionally remain manual (ADR-0019).
4. **REST gaps.** Bearer/API-key authentication and a generated TypeScript client have shipped. Bulk update/delete, related-object serializers,
   CORS, per-operation rate limits, limit/offset and cursor pagination, official OpenAPI-schema validation, and initial
   authenticated/write benchmarks are implemented.
5. **Application layer.** Templates and forms outside the admin, static files, email, cache, i18n, settings/environment
   configuration, signals or events, WebSocket live updates.
6. **Developer experience.** Publish to crates.io (`cargo install caravel-cli`), hot reload, richer scaffolding, fixtures
   and factories, and a single-declaration entity macro (open question in ADR-0003). Rust 1.98 is pinned as the MSRV;
   DTO/ViewSet derives are rejected for now by ADR-0016.
7. **Operations.** TLS to Redis (`rediss://`), a cron-style scheduler and dashboard for jobs, and MySQL/MariaDB. The SQLite
   pool default is recorded in ADR-0017; dependency audits and x86_64/macOS CI legs are implemented.
8. **Trust.** A first tagged release, changelog discipline, signed artifacts, security advisories, and real users.

## Where Caravel is already ahead of the usual add-on stack

* Server-side validation, the 401/403/404 matrix and `If-Match` conflict handling are tested on both SQLite and PostgreSQL.
* Routes and OpenAPI come from one registration, so they cannot drift apart; every documented operation is checked against
  the live router.
* Generated write endpoints are closed by default until a grant exists; `AllowAny` must be written out.
* One self-contained binary, embedded admin UI and Swagger UI, no Node.js or CDN at runtime.

## Suggested order

The M3 slice is complete. Everything that remains is either gated on an ADR (identity, publication, scheduler, templates —
ADR-0021…0024 are written and **Proposed**) or is a small follow-up. The milestone plan is in
[docs/roadmap.md](docs/roadmap.md); the task-level backlog with IDs, priorities and acceptance criteria that used to live
in this file is now [docs/tasks.md](docs/tasks.md), where it is kept in step with the feature matrix and the CHANGELOG.
