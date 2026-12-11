# Changelog

All notable changes to this project are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow [SemVer](https://semver.org/) once
releases begin.

## [Unreleased]

Nothing has been released. Everything below is on `main`.

### Changed — M2 hardening (2026-12-11)

* Superuser account administration (create, deactivate, grant/revoke, password reset) and authenticated self-service password change;
  account changes use conditional ETags, audit in the same transaction and revoke other sessions after password changes.
* Admin and REST model CRUD now insert their audit row in the same transaction as the model write; a failed insert rolls back both.
* Admin UI record deep links, unsaved-form confirmation, theme persistence and keyboard shortcuts.

* Declared Rust 1.98 as the MSRV and added a 1.98 SQLite CI leg alongside the existing stable database legs.
* Added Rust and npm dependency audit gates; the docs site keeps an explicit allowlist for three moderate,
  build-time `css-what` advisories. Updated locked Serde packages to address reported Rust advisories.
* Kept SQLite's one-connection default (ADR-0017) and reran the read-only REST benchmark with its normal warm-up and repetitions.
* Added validation of exported REST OpenAPI documents against the pinned official OpenAPI 3.1 schema in CI.
* Added opt-in CORS with explicit origins and per-operation REST rate limits using the existing process-local or
  Redis-backed `RateLimit` implementations; both databases and a shared Redis budget are covered by tests.

### Added — vertical slice (2026-12-05 / 2026-12-06)

* Workspace with six framework crates: `caravel-core`, `caravel-http`, `caravel-orm`, `caravel-macros`,
  `caravel-admin`, `caravel-cli`, plus the `examples/blog` application.
* `#[derive(AdminModel)]`, composed with SeaORM's `DeriveEntityModel`: static model metadata, field descriptors,
  validation information, typed JSON conversion. Compile-pass and compile-fail (trybuild) tests.
* Generic typed CRUD adapter (`SeaAdapter<M>`) behind the type-erased `ModelAdapter` trait; explicit, application-owned
  model registry (`AdminSite::register`).
* Admin JSON API: discovery, metadata, listing with pagination and allowlisted sort/filter/search, create, retrieve,
  replace, partial update, delete, structured validation errors, safe error responses.
* Embedded metadata-driven React admin UI (Vite, Tailwind, shadcn/ui, TanStack Query/Table), compiled into the binary
  with `rust-embed`; release builds refuse to proceed without it.
* Administrator authentication: Argon2id password hashes, hashed server-side sessions with idle and absolute expiry,
  CSRF synchronizer token plus Origin check, per-user and per-IP login rate limiting, no default credentials.
* Per-model permissions (`view`, `add`, `change`, `delete`) and superusers; audit log of logins and writes with a
  superuser-only API and UI page. Existing administrators become superusers on migration.
* Optimistic concurrency: `ETag` on reads, mandatory `If-Match` on update/delete, atomic conditional writes,
  conflict recovery in the UI.
* `check_schema::<M>()`: compares model metadata with the migrated SQLite table.
* Explicit, version-controlled migrations; `migrate --status`; `runserver` refuses to start with pending migrations.
* CLI: `caravel new`, and project commands `migrate`, `runserver`, `createsuperuser`, `createuser`, `grant`,
  `revoke`, `permissions`. Localhost-only bind unless `--behind-tls-proxy`.
* Security headers, 1 MiB body limit, 30 s request timeout on every route using the base layers.
* Test suites: unit, trybuild, real-SQLite integration (CRUD, migrations, SQL-injection regression, auth, CSRF,
  rate limits, sessions, concurrency, permissions, audit), embedded-asset serving, CLI, scaffold, release-binary
  smoke test, Playwright browser tests.
* GitHub Actions workflow (frontend lint/typecheck/build, Rust fmt/clippy/test, release build + smoke, browser E2E).
* Benchmark harness comparing the blog, a raw Axum baseline and Django on identical data (no results published).
* Documentation: README, AGENTS.md, architecture, ADR-0001 … ADR-0010, security, known issues, roadmap, references.

### Added — native REST framework (2026-12-08)

* **`caravel-rest`** (the eighth crate, ADR-0015; never depends on `caravel-admin`): explicit Create/Update/Patch/Response DTOs with
  server-side validation and `Patch<T>` (absent / `null` / value); function-based views (`Caller`, `Body<T>`, `routes!`); generic views
  (`ListApiView`, `CreateApiView`, `RetrieveApiView`, `UpdateApiView`, `DestroyApiView`, `ListCreateApiView`, `RetrieveUpdateDestroyApiView`);
  `ViewSet` over a `ModelResource` (hooks, `scope`, `object_permission`, allowlisted filter/order/search, page-number pagination);
  custom actions; `RestRouter` (prefix, version, nesting, trailing-slash mode, route-conflict and duplicate-operation-id detection) producing
  routes and OpenAPI 3.1 from one registration; RFC 9457 Problem Details; embedded Swagger UI at `/docs` and `/openapi.json` with a
  configurable access policy (can be disabled). Example: the blog's `Post` API with a `publish` action, public reads of published posts and a
  function-based view in a nested router.
* **`caravel_http::{Principal, Authenticator, AuditSink}`**: the contracts through which REST uses the admin's accounts, sessions (CSRF and
  `Origin` included), per-model grants and audit log; implemented by `AdminSite::authenticator()` / `audit_sink()`. REST ETags are the admin's ETags.
* `AdminConfig::session_cookie_path` (default `/admin`, unchanged) so an application can let the session reach its REST API.
* CLI: `caravel startapp` (Django-style app skeleton with REST, explicit migration and admin registration; prints the four wiring edits),
  `openapi export` (offline), global `--db-max-connections` / `CARAVEL_DB_MAX_CONNECTIONS`; generated projects now include a REST API scaffold.
* `caravel_orm::unchanged::<M>()` (the conditional-write predicate, shared by admin and REST) and `connect_with_pool`.
* Tests: 77 new Rust tests (REST framework against a real database, blog REST integration through real admin sessions, CLI export, scaffold + `startapp`
  end to end), a Playwright test of the REST Swagger UI, REST/OpenAPI/Swagger steps in `scripts/smoke.sh`, CI steps (offline OpenAPI export and artifact,
  baseline query-count test). Mutation spot-check: 13 deliberately introduced security/validation regressions were each caught.
* Benchmarks: the harness compares `GET /api/v1/posts` across caravel-rest, raw Axum and Django REST framework, reports p95, and counts SQL statements per
  request in each stack (`bench/query-counts.sh`). First measured results are in `bench/README.md`.
* Docs: `docs/rest-framework.md`, `rest-security.md`, `rest-openapi.md`, `rest-errors.md`; ADR-0015 (REST framework), ADR-0016 (macro spike: no new macros).

### Fixed — found by running the new tests on PostgreSQL

* **An empty `PATCH` on the admin API returned 500 on PostgreSQL** (SeaORM's no-op update re-selects the row binding the id as `int4`, which collides
  with the `int8` bind used elsewhere for the same SQL in sqlx's per-connection prepared-statement cache). Empty updates now write nothing in both APIs;
  REST binds ids as `i64` like the admin. Regression test: `empty_patch_is_a_harmless_no_op`.

### Changed

* The unexplained benchmark result (Rust below Django) is explained: SeaORM opens a single SQLite connection by default. The default is unchanged; a flag
  and `connect_with_pool` exist and `docs/known-issues.md` records the trade-offs.
* The blog example now sets the session cookie path to `/` (so the REST API accepts the admin session); `Path=/admin` remains the framework default.

### Added — website (2026-12-06)

* Documentation site (`docs-site/`, Astro Starlight): a landing page, a seven-part Django-tutorial-style walkthrough that
  builds a two-model app (Topics and Articles with a real foreign key, roles, audit log, a public route), and the guides,
  reference, design records and project pages synced from `docs/`. Deployed to GitHub Pages by the `Website` workflow.
  Screenshots are generated from running servers by `e2e/tools/`.
* Constraint violations that clients can cause (unique, foreign key, including SQLite's `ON DELETE RESTRICT` variant that
  SeaORM does not classify) now return a readable `422` instead of a generic `500`; the delete dialog shows the specific reason.

### Added — PostgreSQL, Redis, background jobs, OpenAPI (2026-12-06)

* **PostgreSQL** alongside SQLite, chosen from the `DATABASE_URL` scheme; search is `LOWER() LIKE` on both; `check_schema`
  reads `information_schema` on PostgreSQL. `caravel_orm::testing::TestDatabase` gives tests a throwaway database on either
  backend. The whole suite (ORM, 45 integration tests, release-binary smoke, Playwright) passes on PostgreSQL 17; CI runs both.
* **Redis** shared login rate limiter (`--redis-url`): atomic sliding window in Lua, falls back to per-process if Redis is down.
* **Background jobs** (`caravel-tasks`, a seventh crate): thin glue over apalis, `caravel worker`, `Project::run_workers`,
  built-in session purge and opt-in audit-log retention (`--audit-retention-days`).
* **OpenAPI 3.0.3 + Swagger UI**: generated from model metadata, per user; `/admin/api/openapi.json` and `/admin/api/docs/`.
* Production-setup guide, ADR-0011 to ADR-0014.
* CI on GitHub: SQLite and PostgreSQL legs with Redis, release smoke on both, browser tests on both; it fails if any service-backed
  test was skipped.

### Fixed

* Audit pruning deleted entries and wrote its `audit_pruned` note as two steps; they are now one transaction (found by the first
  PostgreSQL CI run).
* Removed unused Vite scaffold files from the admin frontend.
* The hand-written landing page is the site's home page again (the Starlight migration had replaced it with a plain splash);
  the Starlight tutorial and docs sit beneath it.

### Changed

* Project renamed from its working title to **Caravel** before the first commit (crate names, binary, cookie name,
  environment variables, migration names). No deployments existed, so no migration path was needed.

[Unreleased]: https://github.com/aliysefian/caravel/commits/main
