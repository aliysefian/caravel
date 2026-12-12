# Caravel as a framework: comparison and gap list

Status of this document: an **assessment**, written 2026-12-11. The Caravel column is taken from what is implemented and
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
| Authorization | per-model and object permissions, groups | policies/gates | hand-written | per-model `view/add/change/delete`, superusers; REST query scoping and object-level hooks |
| REST API | DRF (add-on) | API resources | hand-written | `caravel-rest`: DTOs, generic views, ViewSets, actions, pagination/filter/order/search, Problem Details, OpenAPI 3.1 + Swagger UI |
| Templates and forms | yes | yes | partial | none |
| Background jobs | Celery (add-on) | Sidekiq / queues | partial | apalis (Redis) with `worker`; no scheduler or dashboard |
| Caching, email, i18n, static files, signals | yes | yes | partial | none |
| Testing support | test client, fixtures | factories, helpers | partial | real-database `TestDatabase` (SQLite and PostgreSQL); no fixtures or factories |
| Scaffolding / CLI | `startproject`, `startapp`, `manage.py` | generators, artisan | generators | `new`, `startapp`, `makemigrations`, `migrate`, `runserver`, users/grants, `worker`, `openapi export` |
| Deployment | WSGI/ASGI + process manager | similar | single binary | single self-contained binary, no Node at runtime |
| Performance | modest | modest | high | one anonymous list endpoint measured: ~2 % below raw Axum, ~38 % above DRF with equal DB parallelism |
| Ecosystem, maturity | huge, mature | huge, mature | small | pre-alpha, not on crates.io, no releases |

## What is needed, most important first

1. **Finish model validation and relation serialization** (roadmap M3). Rich fields, foreign-key metadata, one-to-one
   uniqueness, junction models and admin related selectors are implemented. Custom validator hooks, model-level `clean()`
   and opt-in nested REST reads remain.
2. **Authentication beyond the admin.** User-facing accounts, groups/roles, password change and reset, optional TOTP, and
   bearer/API-key tokens for REST (the `Authenticator` trait is the extension point). This likely needs its own crate, which
   requires an ADR and approval (AGENTS.md).
3. **Migration ergonomics beyond the first generator.** `makemigrations` now writes reviewable files from model/schema
   differences and keeps destructive changes behind a non-runnable guard. Rename detection, defaults, backfills and
   foreign-key cycles intentionally remain manual (ADR-0019).
4. **Admin completeness.** Range and multi-value filters, full-text search, bulk delete/update with confirmation,
   CSV/JSON export and internationalisation remain. Account management, deep links, dirty-form protection, theme switching
   and keyboard shortcuts are implemented.
5. **REST gaps.** Related-object serializers, bulk operations, bearer/API-key authentication and a generated client remain.
   CORS, per-operation rate limits, limit/offset and cursor pagination, official OpenAPI-schema validation, and initial
   authenticated/write benchmarks are implemented.
6. **Application layer.** Templates and forms outside the admin, static files, email, cache, i18n, settings/environment
   configuration, signals or events, WebSocket live updates.
7. **Developer experience.** Publish to crates.io (`cargo install caravel-cli`), hot reload, richer scaffolding, fixtures
   and factories, and a single-declaration entity macro (open question in ADR-0003). Rust 1.98 is pinned as the MSRV;
   DTO/ViewSet derives are rejected for now by ADR-0016.
8. **Operations.** TLS to Redis (`rediss://`), a cron-style scheduler and dashboard for jobs, and MySQL/MariaDB. The SQLite
   pool default is recorded in ADR-0017; dependency audits and x86_64/macOS CI legs are implemented.
9. **Trust.** A first tagged release, changelog discipline, signed artifacts, security advisories, and real users.

## Where Caravel is already ahead of the usual add-on stack

* Server-side validation, the 401/403/404 matrix and `If-Match` conflict handling are tested on both SQLite and PostgreSQL.
* Routes and OpenAPI come from one registration, so they cannot drift apart; every documented operation is checked against
  the live router.
* Generated write endpoints are closed by default until a grant exists; `AllowAny` must be written out.
* One self-contained binary, embedded admin UI and Swagger UI, no Node.js or CDN at runtime.

## Suggested order

Finish item 1 within the existing M3 boundaries. Item 2 (a separate auth crate) remains the next architectural decision
and requires its own ADR and approval before any ninth crate is added.

## Task list by milestone

Priorities: **P0** blocks the milestone · **P1** should ship with it · **P2** nice to have, may slip. Milestone numbers continue
[docs/roadmap.md](docs/roadmap.md) (M1 vertical slice and the REST initial release are done). Every task follows the ground rules
in AGENTS.md: tests on SQLite *and* PostgreSQL, hostile-input cases for every new client-controlled input, no untested claims.

### M2 — Trustworthy for a small team (hardening, no new surface)

| P | Task | Done when |
|---|---|---|
| P0 | [x] `cargo audit` + `npm audit` in CI | CI fails on a known vulnerability; allowlist file for accepted ones |
| P0 | [x] Decide the SQLite pool default (keep 1 or raise) | ADR; `docs/known-issues.md` updated; bench rerun with the chosen default |
| P0 | Pin an MSRV and test it in CI; add x86_64 Linux leg | `rust-version` in Cargo.toml; CI matrix green |
| P1 | [x] User and permission management in the admin UI (list, create, deactivate, grant/revoke) | API + UI + audit entries; 401/403/404 matrix tested; Playwright |
| P1 | [x] Password change (self-service) and admin-initiated reset | server-side rules reused from `auth`; audited; e2e |
| P1 | [x] Audit log written in the same transaction as the change | `admin` and `rest` writes atomic with their audit row; test that a failed audit insert rolls back |
| P1 | [x] REST: CORS layer (opt-in, explicit origins) and per-endpoint rate limiting (reuse `RateLimit`, Redis-shared) | tests incl. preflight, denied origin, 429 + `Retry-After` |
| P1 | [x] REST: validate the OpenAPI document against the official 3.1 JSON Schema in CI | CI step; fails on an invalid document |
| P2 | [x] Admin UI: deep links (`#/posts/42`), dirty-form warning, dark-mode toggle, keyboard shortcuts | Playwright |
| P2 | [x] Benchmarks: authenticated list, retrieve, create; publish results with `environment.txt` | `bench/README.md` table, `bench/run.sh --path` variants |
| P2 | macOS CI leg | green |

The Rust 1.98/x86_64 and macOS jobs are implemented in `.github/workflows/ci.yml`. They remain unchecked until this commit has
completed successfully on the corresponding GitHub-hosted runners; local Rust 1.98, x86_64 Linux, SQLite and PostgreSQL checks pass.

### M3 — Richer models (the biggest unblocker for real apps)

| P | Task | Done when |
|---|---|---|
| P0 | ✅ Field types: dates/times (chrono), decimals, enums (select), UUID primary keys, JSON | `AdminModel` derive + `FieldKind` + validation + UI widgets + REST DTOs; trybuild cases; both DBs |
| P0 | ✅ Foreign keys: `#[admin(fk)]`, related-record display, paginated selector | scalar ids in admin/REST DTOs; FK/schema fixtures on both DBs; nested expansion remains a separate P1 task |
| P0 | ✅ `makemigrations`: generate a reviewable migration *file* from model vs. schema diff | never auto-applies; destructive ops need an explicit flag in the file; SQLite/PostgreSQL test harness coverage (ADR-0019) |
| P1 | Validators: unique (DB-backed), ranges, regex, custom `fn` hooks, model-level `clean()` | shared by admin and REST; field-level 422s |
| P1 | [x] REST: limit/offset and cursor pagination | `Pagination` trait impls; boundary tests; OpenAPI params |
| P1 | REST: related-object serializers (nested read, id write) | explicit read expansion and allowlisted id writes; hostile cases |
| P1 | Admin list features: range and multi-value filters, full-text search (SQLite FTS5 / PG tsvector), column chooser | allowlisted, parameterised; injection regressions |
| P1 | Bulk delete/update with confirmation (admin + REST bulk endpoints) | permission-checked per row, audited, `If-Match` semantics defined |
| P2 | CSV/JSON export | streaming; permission-checked; size cap |
| P2 | [x] Read caching: `If-None-Match` → 304 | admin and REST |
| P2 | Groups/roles and a row-level permission hook | ADR; migrations with stable names |

### M4 — Beyond one box (auth, apps, operations)

| P | Task | Done when |
|---|---|---|
| P0 | **Auth crate** (`caravel-auth`, ninth crate; ADR + approval): user-facing accounts, groups, sessions, password reset, TOTP | admin becomes a consumer of it; `Authenticator` impls for session and bearer/API-key tokens |
| P0 | REST bearer / API-key authentication (behind the auth crate) | token hashing at rest, expiry, revocation, rate-limited issuance; tests |
| P0 | Publish crates to crates.io; `cargo install caravel-cli`; embed `frontend/dist` in the package | `caravel new` works without `--framework-path` |
| P1 | Release process: tagged versions, changelog discipline, signed artifacts, security advisories | first `v0.1.0` |
| P1 | Job scheduler (cron-style) and a minimal jobs dashboard in the admin | tested with real Redis |
| P1 | TLS to Redis (`rediss://`) | `redis` crate TLS feature; smoke on a TLS Redis |
| P2 | MySQL / MariaDB | full suite on a third backend |
| P2 | OpenAPI client generation example (TypeScript) checked in CI | generated client calls the blog API in a test |

### M5 — Application layer (becoming a full-stack framework)

| P | Task | Done when |
|---|---|---|
| P0 | Templates and forms outside the admin (server-rendered pages, CSRF, form validation reusing `ValidationErrors`) | ADR on the template engine; blog gets a public HTML front end |
| P1 | Static files, email backend, cache abstraction, settings/environment configuration | each with a real-service test or an in-memory fallback |
| P1 | i18n for admin UI and validation messages | message catalogs; e2e in two locales |
| P2 | Signals/events, WebSocket live updates in the admin | ADR first |
| P2 | Fixtures and factories for tests; hot reload for `runserver` | documented in `docs/development.md` |

### Cross-cutting, every milestone

* Keep the SQLite + PostgreSQL matrix green and CI failing on skipped service tests.
* Update `docs/features.md`, `docs/known-issues.md`, `docs/roadmap.md` and the CHANGELOG with each task; mark unimplemented
  syntax as proposed.
* No new procedural macro without compile-pass/compile-fail tests and an ADR (ADR-0016 applies to REST derives).
