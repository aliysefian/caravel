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
| [M2](#m2--trustworthy-enough-for-a-small-team-) | A small team can run it without reading the source | 🔧 one blocker: a green GitHub CI run |
| [M3](#m3--richer-models-) | Most "CRUD over a few tables" apps need no custom code | ✅ |
| [M4](#m4--beyond-one-box-identity-distribution-operations-) | Identity beyond the admin, `cargo install`, operations | ⏸ four ADRs proposed, none accepted |
| [M5](#m5--application-layer-) | Pages, forms, email, cache, i18n: a full-stack framework | ⏸ ADR proposed |
| [M6](#m6--stable-10-) | API stability, audit, 1.0 | ⬜ |

Caravel today is a model-driven **admin** plus a **REST framework** on Axum and SeaORM, with SQLite and PostgreSQL,
Redis-shared rate limits, apalis background jobs, OpenAPI and an embedded UI. It is not yet a full-stack web
framework (no templates, forms, email, cache or i18n), it has no non-admin identity, and it is not published.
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
* ⬜ Bearer / API-key authentication and a generated client are M4 work (they wait for the auth crate, ADR-0021)

## M2 — Trustworthy enough for a small team 🔧

Goal: a team can run it on an internal network without reading the source first.

* ✅ User and permission management in the UI; self-service password change and admin reset; audit rows share the
  transaction of the write they describe (ADR-0018)
* ✅ UI: deep links, dirty-form warning, keyboard shortcuts, dark mode; Vite leftovers removed; licences, `SECURITY.md`
* ✅ `cargo audit` and `npm audit` gates; SQLite pool default decided (ADR-0017) and re-benchmarked
* ✅ Rust 1.98 pinned as MSRV; x86_64 Linux and macOS legs **defined** in `.github/workflows/ci.yml`
* 🔧 **Blocker — CI has not run on GitHub since 2026-12-09.** The workflow file was unparsable (an unquoted `: ` in a
  step name), so every push from the REST release to the groups/row-level work produced a zero-job failure. The fix
  is in the tree (2026-12-13, `scripts/check-workflows.py` now catches it locally); M2 closes when one push is green on
  all five jobs, including the Rust 1.98 and macOS legs. Everything since M1 is verified locally on both databases
  ([development.md](development.md)), not yet on GitHub.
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
* Follow-ups carried into M4 (small, no new crate): ✅ group management in the admin UI (2026-12-13); a request-context
  create hook so ownership can be derived server-side; nested relation writes.

## M4 — Beyond one box: identity, distribution, operations ⏸

Goal: Caravel can be installed with `cargo install`, authenticate callers that are not admin staff, and be operated
(scheduled jobs, TLS everywhere) without reading the source. Four decisions gate this milestone; each has a **Proposed**
ADR ready for review:

| Decision | ADR | Unblocks |
|---|---|---|
| A ninth crate, `caravel-auth` | [0021](adr/0021-auth-crate.md) | accounts beyond staff, bearer / API-key tokens, TOTP, recovery |
| Release and publication process | [0022](adr/0022-release-and-publication.md) | crates.io, `cargo install caravel-cli`, `v0.1.0`, signed artifacts, advisories |
| Scheduler and jobs dashboard | [0023](adr/0023-scheduler-and-jobs-dashboard.md) | cron-style schedules for application jobs, operator visibility |
| Templates and forms (M5, but affects crate count) | [0024](adr/0024-templates-and-forms.md) | the application layer |

Work items (see [tasks.md](tasks.md#m4--beyond-one-box-identity-distribution-operations-) for acceptance criteria):

* ⏸ **Identity** (ADR-0021): `caravel-auth` owns accounts, sessions, groups and grants; the admin becomes a consumer;
  `is_staff` gates the admin; REST gets `Authorization: Bearer` tokens (hashed at rest, expiring, revocable,
  rate-limited issuance) behind the existing `Authenticator` trait; optional TOTP; admin-issued single-use recovery links
  (email-based recovery waits for M5's email backend)
* 🔧 **M3 follow-ups**: ✅ group management UI; request-context create hook for ownership; nested relation writes (explicit, allowlisted)
* ⏸ **Distribution** (ADR-0022): publish the eight crates in lockstep; `caravel-admin` ships `frontend/dist`; `caravel new`
  works without `--framework-path`; `v0.1.0` tagged with changelog, provenance attestations and a security-advisory process
* ⏸ **Operations** (ADR-0023): declared cron-style schedules with single-enqueuer locking; read-only jobs dashboard in the
  admin with superuser retry/cancel and audit; TLS to Redis (`rediss://`); MySQL/MariaDB as a third backend (P2)
* ⬜ **Evidence**: authenticated admin API benchmarked against an equivalent Django admin; PostgreSQL and write-heavy
  samples; a generated TypeScript client exercised in CI

Exit: `cargo install caravel-cli && caravel new demo` builds and serves a project that authenticates a REST client with a
token, runs a scheduled job, and shows the job in the admin — all covered on SQLite and PostgreSQL, CI green.

## M5 — Application layer ⏸

Goal: Caravel becomes a full-stack framework in the Django sense: server-rendered pages and forms outside the admin,
plus the supporting services applications always end up needing.

* ⏸ Templates and forms ([ADR-0024](adr/0024-templates-and-forms.md)): engine, autoescaping, CSRF, forms that reuse
  `ValidationErrors`; the blog gets a public HTML front end
* ⬜ Static files (embedded, hashed names, cache headers); email backend (SMTP + in-memory test backend; unlocks password
  recovery by email); cache abstraction (in-memory + Redis); typed settings from environment/files
* ⬜ i18n: message catalogs for the admin UI and validation messages; e2e in two locales
* ⬜ Signals/events, WebSocket live updates in the admin (ADR first)
* ⬜ Developer experience: fixtures and factories for tests; hot reload for `runserver`; richer scaffolding

Exit: the blog example serves a public, server-rendered, localized site with a contact form that sends email, with
the admin and REST unchanged behind it.

## M6 — Stable 1.0 ⬜

Goal: an API someone else can depend on.

* ⬜ Public API review and freeze (`#[non_exhaustive]`, sealed traits where needed), documented deprecation policy,
  MSRV policy applied in practice
* ⬜ Independent security review / penetration test of the admin, REST and auth surfaces; fixes shipped
* ⬜ Field-level permissions and time-limited grants; composite / application-assigned primary keys (or a documented "never")
* ⬜ Plugin points (admin pages, CLI subcommands, REST authenticators) — explicit registration, still no global registries
* ⬜ Performance: `COUNT(*)` strategy for large tables, true server-side export cursors, FTS relevance ranking, measured
* ⬜ Support policy: which versions receive security fixes; `SECURITY.md` updated accordingly

## Now / next / later

* **Now:** push the CI fix and get a green run (closes M2); review ADR-0021…0024.
* **Next:** whichever of M4's gated items is approved first. The recommended order is ADR-0022 (publication) → ADR-0021
  (auth) → ADR-0023 (scheduler), because publication makes everything after it testable by outsiders.
* **Later:** M5 after at least one M4 item has shipped and `v0.1.0` exists; M6 when there are users.

## Explicitly not planned

Python bindings or Django compatibility; a custom HTTP server, async runtime or database driver; automatic
destructive migrations; default credentials; running without authentication; derive macros that generate REST DTOs or
policies (ADR-0016); customised, hand-written admin pages per model (the admin stays metadata-driven).

## How this page changes

A milestone item moves to ✅ only together with the test that proves it and an entry in `docs/features.md`. Items that
need an ADR stay ⏸ until the ADR is **Accepted**; an ADR being Proposed is preparation, not approval.
