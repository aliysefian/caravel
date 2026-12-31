# Roadmap

Milestones, not dates. Every item below is either **done on `main`** with the test that proves it, or **planned** and
therefore subject to the scope rule in [AGENTS.md](../AGENTS.md): work beyond the current milestone needs agreement
first (open an issue), and anything that adds a crate, a macro or a new kind of client input needs an ADR.
The task-level breakdown (IDs, priorities, acceptance criteria, dependencies) is in [tasks.md](tasks.md); this page is
the map, that page is the backlog. Status: ✅ done · 🔧 in progress · ⬜ planned · ⏸ needs a decision before work starts.

## Where the project stands (2026-12-13)

| Milestone | Goal | Status |
|---|---|---|
| [M1](#m1--vertical-slice-) | One model, one database, one admin, end to end | ✅ |
| [REST](#rest-framework--initial-release-adr-0015) | A native REST framework on the same security model | ✅ |
| [M2](#m2--trustworthy-enough-for-a-small-team-) | A small team can run it without reading the source | ✅ |
| [M3](#m3--richer-models-) | Most "CRUD over a few tables" apps need no custom code | ✅ |
| [M4](#m4--beyond-one-box-identity-distribution-operations-) | Identity beyond the admin, `cargo install`, operations | 🔧 0021/0022/0023 accepted |
| [M5](#m5--application-layer-) | Pages, forms, email, cache, i18n: a full-stack framework | 🔧 0024 accepted |
| [M6](#m6--stable-10-) | API stability, audit, 1.0 | ⬜ |

Caravel today is a model-driven **admin** plus a **REST framework** on Axum and SeaORM, with SQLite and PostgreSQL,
Redis-shared rate limits, apalis background jobs, OpenAPI and an embedded UI. It is not yet a full-stack web
framework (no i18n or static-file pipeline yet), and it is not published.
The comparison with Django, Rails and Loco that motivates the order below is in [../feats.md](../feats.md).

## M1 — Vertical slice ✅

Details in [features.md](features.md) and the [CHANGELOG](../CHANGELOG.md).

* ✅ `AdminModel` derive composed with SeaORM; typed CRUD adapter; explicit registry
* ✅ Admin JSON API with validation, allowlists, structured errors
* ✅ Embedded metadata-driven React UI
* ✅ Auth (Argon2id, sessions, CSRF, rate limits), per-model permissions, audit log
* ✅ Optimistic concurrency (ETag / If-Match, atomic)
* ✅ Explicit migrations, `check_schema`
* ✅ CLI (`new`, `migrate`, `runserver`, user and permission commands)
* ✅ Test pyramid incl. real-SQLite integration and browser tests; CI definition; benchmark harness

## REST framework ✅ (initial release, ADR-0015)

* ✅ `caravel-rest`: DTOs, function-based views, generic views, ViewSet, custom actions, `RestRouter`, Problem Details,
  page-number / limit-offset / cursor pagination, filter/order/search, related-object expansion, bulk update/delete,
  opt-in CORS and per-operation rate limits, OpenAPI 3.1 validated against the official schema, embedded Swagger UI,
  `startapp`, `openapi export`
* Bearer / API-key authentication was deferred to M4 (it waited for the auth crate, ADR-0021) and shipped there as M4-04, as did a generated TypeScript client (M4-15)

## M2 — Trustworthy enough for a small team ✅

Goal: a team can run it on an internal network without reading the source first.

* ✅ User and permission management in the UI; self-service password change and admin reset; audit rows share the
  transaction of the write they describe (ADR-0018)
* ✅ UI: deep links, dirty-form warning, keyboard shortcuts, dark mode; Vite leftovers removed; licences, `SECURITY.md`
* ✅ `cargo audit` and `npm audit` gates; SQLite pool default decided (ADR-0017) and re-benchmarked
* ✅ Rust 1.98 pinned as MSRV; x86_64 Linux (stable and 1.98) and macOS legs green on GitHub
* ✅ CI green on GitHub (2026-12-13, [run](https://github.com/aliysefian/caravel/actions/runs/49152212041)). The workflow file had been unparsable from 2026-12-09, so no
  push ran there in that window; it is fixed, and `scripts/check-workflows.py` catches that mistake locally.
* ↪ Optional TOTP moved to M4: it belongs to the auth crate rather than to the admin's account tables.

## M3 — Richer models ✅

Goal: most "CRUD over a few tables" applications need no custom code.

* ✅ Field types: dates/times/UTC date-times, decimals, enums, UUID primary keys, JSON; fixtures on both databases
* ✅ Integer and UUID foreign keys with permission-aware selectors; one-to-one and many-to-many through explicit relations
* ✅ Validators (unique, range, regex, custom `fn`), model-level `clean()`, shared by admin and REST
* ✅ List tooling: range and multi-value filters, FTS5 / `tsvector` search, persisted column chooser
* ✅ Atomic bounded bulk update/delete (admin + REST); bounded streaming CSV/JSON export; `If-None-Match` → 304
* ✅ REST limit/offset and cursor pagination; explicit `include=` expansion
* ✅ Reviewable `makemigrations` (ADR-0019)
* ✅ Groups and the row-level permission hook (ADR-0020)
* Follow-ups carried into M4 (small, no new crate): ✅ group management in the admin UI (2026-12-13); ✅ a request-context
  create hook so ownership can be derived server-side (2026-12-13); nested relation writes.

## M4 — Beyond one box: identity, distribution, operations 🔧

Goal: Caravel can be installed with `cargo install`, authenticate callers that are not admin staff, and be operated
(scheduled jobs, TLS everywhere) without reading the source. Four decisions gate this milestone; **0021–0024 are
all Accepted**:

| Decision | ADR | Unblocks |
|---|---|---|
| A ninth crate, `caravel-auth` | [0021](adr/0021-auth-crate.md) | accounts beyond staff, bearer / API-key tokens, TOTP, recovery |
| Release and publication process | [0022](adr/0022-release-and-publication.md) | crates.io, `cargo install caravel-cli`, `v0.1.0`, signed artifacts, advisories |
| Scheduler and jobs dashboard | [0023](adr/0023-scheduler-and-jobs-dashboard.md) | cron-style schedules for application jobs, operator visibility |
| Templates and forms (M5, but affects crate count) | [0024](adr/0024-templates-and-forms.md) | the application layer |

Work items (see [tasks.md](tasks.md#m4--beyond-one-box-identity-distribution-operations-) for acceptance criteria):

* 🔧 **Identity** (ADR-0021, accepted): `caravel-auth` owns accounts, sessions, groups and grants; the admin becomes a consumer;
  ✅ `is_staff` gates the admin (M4-03); ✅ REST gets `Authorization: Bearer` tokens (hashed at rest, expiring, revocable,
  rate-limited issuance) behind the existing `Authenticator` trait (M4-04); ✅ tokens are manageable in the admin UI and
  CLI (`createtoken`/`revoketoken`/list, secret shown once, M4-05); ✅ admin-issued single-use password-reset tokens
  (M4-07: hashed at rest, one-hour expiry, single use, audited; email delivery came with M5-13); ✅ own-session
  management in the admin UI and API (list/revoke own sessions, a revoked session is 401 on its next request, M4-08);
  ✅ optional two-factor login (TOTP, recovery codes, superuser and CLI reset, M4-06)
* 🔧 **M3 follow-ups**: ✅ group management UI; ✅ request-context create hook for ownership (`RowPolicy::on_create`); ✅ nested relation writes (explicit, allowlisted);
  ✅ REST `HEAD`/`OPTIONS`/406 negotiation (M4-33)
* 🔧 **Distribution** (ADR-0022, accepted): ✅ `caravel-admin` ships `frontend/dist` (packaging proven with
  `cargo package --list`) and the release workflow builds the UI before publishing (M4-11; ADR-0022 amended —
  packaging verifies in debug, so the workflow enforces "no UI, no publish"); ⏸ publish the ten crates in lockstep
  (M4-12, blocked on crates.io credentials); `caravel new` works without `--framework-path`; `v0.1.0` tagged with
  changelog, provenance attestations and a security-advisory process
* 🔧 **Operations** (ADR-0023, accepted): ✅ declared cron-style schedules with single-enqueuer locking (M4-20/M4-21);
  ✅ jobs dashboard in the admin (M4-22): queues/runs/schedules page, superuser retry/cancel with audit; ✅ TLS to Redis
  (`rediss://`, M4-23); MySQL/MariaDB as a third backend (P2, M4-24, needs an ADR)
* ✅ **Evidence**: signed-in admin benchmarked against an equivalent Django admin, on PostgreSQL and with writes (M4-25); ✅ a generated TypeScript client exercised in CI (M4-15)

Exit: `cargo install caravel-cli && caravel new demo` builds and serves a project that authenticates a REST client with a
token, runs a scheduled job, and shows the job in the admin — all covered on SQLite and PostgreSQL, CI green.

## M5 — Application layer 🔧

Goal: Caravel becomes a full-stack framework in the Django sense: server-rendered pages and forms outside the admin,
plus the supporting services applications always end up needing.

* ✅ Templates and forms ([ADR-0024](adr/0024-templates-and-forms.md)): engine, autoescaping, CSRF, forms that reuse
  `ValidationErrors`; the blog gets a public HTML front end
* ✅ Email backend (SMTP + in-memory test backend, M5-05); ✅ application cache (in-memory + Redis, M5-06)
* ✅ Static files (embedded, hashed names, cache headers, M5-04); ✅ typed settings from environment/files (M5-07); ✅ sign-in, sign-out and
  password recovery by email on public pages (M5-13, M5-14, [ADR-0029](adr/0029-accounts-on-public-pages.md))
* ✅ Image and file fields, uploads in the admin and REST, media storage (M5-15,
  [ADR-0028](adr/0028-media-files-and-uploads.md))
* ⬜ i18n: message catalogs for the admin UI and validation messages; e2e in two locales
* ⬜ Signals/events, WebSocket live updates in the admin (ADR first)
* 🔧 Developer experience: ✅ fixtures and factories for tests (M5-11); ✅ `runserver --reload` and richer scaffolding (M5-12)

Exit: the blog example serves a public, server-rendered, localized site with a contact form that sends email, with
the admin and REST unchanged behind it.

## M6 — Stable 1.0 ⬜

Goal: an API someone else can depend on.

* ✅ Public API review and freeze (`#[non_exhaustive]` on every open enum — error types, field/filter and permission
  vocabularies, CLI commands; `AdminConfig` behind `Default`; extension-point traits stay open), deprecation policy
  in CONTRIBUTING.md, `cargo semver-checks` in CI (skips until the first tag); MSRV policy applied in practice
* ✅ Independent security review of the admin, REST and auth surfaces (three audits, 2026-12-24): no confirmed
  vulnerabilities; hardening fixes shipped — per-account rate limit on password-change verification, fail-closed
  `Contains`/`StartsWith` filters, integer-bound rejection for non-integer JSON numbers, unified FK-violation
  classifier; the CSRF-at-rest asymmetry is documented as deliberate (`docs/security.md`)
* ⏸ Field-level permissions and time-limited grants (ADR-0025, accepted; after `v0.1.0`); ✅ composite and application-assigned
  primary keys: documented as not supported (ADR-0026)
* ⏸ Plugin points (admin pages, CLI subcommands, REST authenticators) — explicit registration, still no global registries;
  waits until someone needs them (ADR-0027)
* ✅ Performance (M6-06, measured 2026-12-24): cached list totals (`CountCache`, bounded staleness — authenticated list
  281 → 1,284–1,314 req/s at 64 connections), streaming export (sea-orm `stream`; peak RSS 86 → 27 MB at the default pool,
  40 req/s at 8 connections), FTS relevance ranking on admin lists (SQLite bm25, PostgreSQL `ts_rank`)
* ⬜ Support policy: which versions receive security fixes; `SECURITY.md` updated accordingly

## Now / next / later

* **Now:** `v0.1.0` (M4-12…M4-14), which needs crates.io credentials.
* **Next:** permissions per field and grants that expire (M6-03, ADR-0025).
* **Later:** M5-08 (translations) and M4-24 (MySQL), which need an ADR each; the rest of M5; M6 when there are users.

## Explicitly not planned

Python bindings or Django compatibility; a custom HTTP server, async runtime or database driver; automatic
destructive migrations; default credentials; running without authentication; derive macros that generate REST DTOs or
policies (ADR-0016); customised, hand-written admin pages per model (the admin stays metadata-driven).

## How this page changes

A milestone item moves to ✅ only together with the test that proves it and an entry in `docs/features.md`. Items that
need an ADR stay ⏸ until the ADR is **Accepted**; an ADR being Proposed is preparation, not approval.
