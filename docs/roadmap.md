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

* ✅ CI runs on GitHub on both databases; ✅ `cargo audit` and `npm audit` gates added (GitHub run pending)
* ✅ Explained the benchmark anomaly as SQLite's one-connection default, retained that default in ADR-0017, and published
  measured reruns with environment details
* ✅ User and permission management in the UI (list users, create, deactivate, grant/revoke) with audit entries
* ✅ Password change (self-service) and admin-initiated reset; optional TOTP second factor is not implemented
* ✅ Model and account writes share a transaction with their audit row; CSV/JSON export is done (retention is done: `worker --audit-retention-days`)
* ✅ UI: deep links to records (`#/posts/42`), dirty-form warning, keyboard shortcuts, dark-mode toggle
* 🔧 Rust 1.98 pinned and added to the x86_64 Linux CI matrix; macOS CI pending
* ✅ Vite scaffold leftovers removed; `LICENSE-*` and `SECURITY.md` in place

## REST framework ✅ (initial release, ADR-0015) — implemented on `main`

* ✅ `caravel-rest`: DTOs, function-based views, generic views, ViewSet, custom actions, `RestRouter`, Problem Details, pagination/filter/order/search,
  OpenAPI 3.1 + embedded Swagger UI, `startapp`, `openapi export`
* ⬜ Not done, proposed: bearer/API-key authentication behind the existing `Authenticator` trait and generating a client
  (bulk update/delete, limit/offset and cursor pagination, related-object serializers, official OpenAPI schema validation and opt-in CORS / per-operation rate limits are implemented);
  cross-framework authenticated/write benchmarks (short Caravel-only samples now exist); the SQLite pool default is retained by ADR-0017

## M3 — Richer models ✅ (on `main`)

Goal: most "CRUD over a few tables" applications need no custom code.

* ✅ Field types: dates/times/UTC date-times (chrono), decimals, enums (select), UUID primary keys and JSON, including
  compile-time, SQLite and PostgreSQL fixtures
* ✅ Integer foreign keys: `#[admin(fk = "slug")]`, paginated select/search and related-record display for viewable targets
* ✅ One-to-one and many-to-many through explicit SeaORM relations, unique constraints and junction models; schema checks for declared keys
* ✅ Validators: unique (DB-backed), ranges, regex, custom `fn` hooks; model-level `clean()`
* ✅ List features: range and multi-value filters, full-text search (SQLite FTS5 / PostgreSQL `tsvector`) and a persisted
  column chooser
* ✅ Bulk delete/update with confirmation (admin + REST; per-row permission/ETag/audit, atomic and bounded)
* ✅ Bounded streaming CSV/JSON export: `GET /models/{slug}/export`, permission-checked, capped at 10 000 records
  (`X-Caravel-Truncated`), CSV follows RFC 4180; the row set is materialized with the cap in the adapter and streamed
  lazily over HTTP (see known issues)
* ✅ Read caching: `If-None-Match` → 304 on admin and REST retrieve endpoints
* ✅ REST limit/offset and primary-key cursor pagination, with boundary and OpenAPI coverage
* ✅ REST related-object serializers: explicit `include=` expansion, batched loading and scalar-id writes
* ✅ `makemigrations`: generate a migration *file* from the difference between models and the current schema for the
  developer to review and commit. Never applied automatically; never destructive without an explicit flag in the file
* ✅ Groups/roles; row-level permission hook (ADR-0020): CLI-managed groups merged into effective permissions;
  application-supplied row policies enforced at the adapter boundary (hidden rows are 404, never 412);
  the blog `notes` model demos owner-only rows on both surfaces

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
