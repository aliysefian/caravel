# Roadmap

Milestones, not dates. Everything after **M1** is *proposed*: the project keeps a narrow scope, and work beyond
the current milestone needs agreement first (open an issue). Status: ✅ done · 🔧 in progress · ⬜ planned.

## M1 — Vertical slice ✅ (on `main`)

One model, one database, one admin, end to end. Details in [features.md](features.md) and the
[CHANGELOG](../CHANGELOG.md).

* ✅ `AdminModel` derive composed with SeaORM; typed CRUD adapter; explicit registry
* ✅ Admin JSON API with validation, allowlists, structured errors
* ✅ Embedded metadata-driven React UI
* ✅ Auth (Argon2id, sessions, CSRF, rate limits), per-model permissions, audit log
* ✅ Optimistic concurrency (ETag / If-Match, atomic)
* ✅ Explicit migrations, `check_schema`
* ✅ CLI (`new`, `migrate`, `runserver`, user and permission commands)
* ✅ Test pyramid incl. real-SQLite integration and browser tests; CI definition; benchmark harness

## M2 — Trustworthy enough for a small team 🔧

Goal: a team can run it on an internal network without reading the source first.

* ✅ CI runs on GitHub on both databases; ⬜ add `cargo audit` and `npm audit`
* ⬜ Explain the benchmark anomaly (Rust targets slower than Django in a throwaway run); profile the sqlx/SQLite path;
  publish a first measured result set with its environment file
* ⬜ User and permission management in the UI (list users, create, deactivate, grant/revoke) with audit entries
* ⬜ Password change (self-service) and admin-initiated reset; optional TOTP second factor
* ⬜ Audit log: write in the same transaction as the change; CSV export (retention is done: `worker --audit-retention-days`)
* ⬜ UI: deep links to records (`#/posts/42`), dirty-form warning, keyboard shortcuts, dark-mode toggle
* ⬜ Pin an MSRV and test it in CI; test on x86_64 Linux and macOS
* ✅ Vite scaffold leftovers removed; `LICENSE-*` and `SECURITY.md` in place

## REST framework ✅ (initial release, ADR-0015) — implemented on `main`

* ✅ `caravel-rest`: DTOs, function-based views, generic views, ViewSet, custom actions, `RestRouter`, Problem Details, pagination/filter/order/search,
  OpenAPI 3.1 + embedded Swagger UI, `startapp`, `openapi export`
* ⬜ Not done, proposed: bearer/API-key authentication behind the existing `Authenticator` trait; per-endpoint rate limiting; limit/offset and cursor
  pagination; related-object serializers and bulk operations; CORS; validating the document against the official schema and generating a client;
  authenticated/write benchmarks; a decision on the SQLite pool-size default

## M3 — Richer models ⬜

Goal: most "CRUD over a few tables" applications need no custom code.

* ⬜ Field types: dates/times (chrono), decimals, enums (select), UUID primary keys, JSON
* ✅ Integer foreign keys: `#[admin(fk = "slug")]`, paginated select/search and related-record display for viewable targets
* ✅ One-to-one and many-to-many through explicit SeaORM relations, unique constraints and junction models; schema checks for declared keys
* ⬜ Validators: unique (DB-backed), ranges, regex, custom `fn` hooks; model-level `clean()`
* ⬜ List features: range and multi-value filters, full-text search (SQLite FTS5), column chooser, CSV/JSON export,
  bulk delete/update with confirmation (permission-checked, audited)
* ⬜ Read caching: `If-None-Match` → 304
* ⬜ `makemigrations`: generate a migration *file* from the difference between models and the current schema for the
  developer to review and commit. Never applied automatically; never destructive without an explicit flag in the file
* ⬜ Groups/roles; row-level permission hook

## M4 — Beyond one box ⬜

* ✅ PostgreSQL; ✅ shared login rate limiter through Redis (sessions already shared via the database)
* ⬜ TLS to Redis (`rediss://`), a cron-style scheduler and dashboard for background jobs, MySQL/MariaDB
* ⬜ Publish crates to crates.io (`caravel-core`, `-http`, `-orm`, `-macros`, `-admin`, `-cli` are free as of
  2026-12-06); embed `frontend/dist` in the published `caravel-admin` package; `cargo install caravel-cli`
* ⬜ Release process: tagged versions, changelog discipline, signed artifacts, security advisories
* ⬜ Benchmarks of the authenticated admin API against an equivalent Django admin setup

## Later / maybe

Application-level forms and templates outside the admin, WebSocket live updates, plugin points, i18n. Only if the earlier milestones prove the model is worth it.

## Explicitly not planned

Python bindings or Django compatibility; a custom HTTP server, async runtime or database driver; automatic
destructive migrations; default credentials; running without authentication.
