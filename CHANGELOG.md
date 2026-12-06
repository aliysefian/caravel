# Changelog

All notable changes to this project are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow [SemVer](https://semver.org/) once
releases begin.

## [Unreleased]

Nothing has been released. Everything below is on `main`.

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
