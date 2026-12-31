# Task list and milestones

The backlog behind [roadmap.md](roadmap.md). One row per task, stable IDs (`M4-03`), so issues, commits and ADRs can
refer to them. Priorities: **P0** blocks the milestone · **P1** should ship with it · **P2** may slip.
Status: ✅ done · 🔧 in progress · ⬜ open · ⏸ blocked on a decision (the ADR named in *Needs* must be **Accepted** first).

Every task, whatever its size, follows [AGENTS.md](../AGENTS.md): server-side validation is the authority; tests on SQLite
**and** PostgreSQL; a hostile-input case for every new client-controlled input; every admin write through the `model()`
guard with `If-Match` and an audit row; no new crate or macro without an ADR; `docs/features.md`, `docs/known-issues.md`
and the CHANGELOG updated in the same change; nothing claimed that is not tested. "Done when" is the acceptance test, not
a description of the work.

## M2 — Trustworthy for a small team (hardening) ✅

| ID | P | Status | Task | Done when | Needs |
|---|---|---|---|---|---|
| M2-01 | P0 | ✅ | `cargo audit` + `npm audit` gates | CI fails on a known vulnerability; allowlist for accepted build-time advisories | — |
| M2-02 | P0 | ✅ | SQLite pool default decided | ADR-0017; bench rerun with the chosen default | — |
| M2-03 | P0 | ✅ | MSRV pinned (1.98) and checked; x86_64 Linux leg | `rust-version` in `Cargo.toml`; 1.98 leg in `ci.yml` | — |
| M2-04 | P1 | ✅ | Account management UI (list, create, deactivate, grant/revoke) | 401/403/404 matrix; audit; Playwright `m2-accounts.spec.ts` | — |
| M2-05 | P1 | ✅ | Password change and admin reset | other sessions revoked; e2e | — |
| M2-06 | P1 | ✅ | Transactional audit | failed audit insert rolls the write back (ADR-0018) | — |
| M2-07 | P1 | ✅ | REST CORS (explicit origins) and per-operation rate limits | preflight, denied origin, 429 + `Retry-After`, Redis-shared budget | — |
| M2-08 | P1 | ✅ | OpenAPI validated against the official 3.1 JSON Schema in CI | `scripts/validate-openapi.py` step | — |
| M2-09 | P2 | ✅ | Admin UI: deep links, dirty-form warning, dark mode, shortcuts | `m2-admin-ui.spec.ts` | — |
| M2-10 | P2 | ✅ | Authenticated benchmarks (list, retrieve, create) | `bench/README.md` table with `environment.txt` | — |
| M2-11 | P0 | ✅ | **CI green on GitHub.** The workflow was unparsable from 2026-12-09 to 2026-12-13 (zero-job runs); fixed, `scripts/check-workflows.py` added | all seven jobs green on `5a9b60a` ([run](https://github.com/aliysefian/caravel/actions/runs/49152212041)); the first run after the fix also exposed and led to fixing a broken accounts browser test | — |
| M2-12 | P2 | ✅ | macOS leg verified | `Rust (macOS, SQLite)` green in M2-11's run; `requirements.md` updated | — |

## M3 — Richer models ✅

| ID | P | Status | Task | Done when | Needs |
|---|---|---|---|---|---|
| M3-01 | P0 | ✅ | Dates/times, decimals, enums, UUID keys, JSON | `orm/tests/field_types.rs` on both databases; trybuild | — |
| M3-02 | P0 | ✅ | Foreign keys with permission-aware selectors; 1:1 and M:N via explicit relations | relation fixtures on both databases | — |
| M3-03 | P0 | ✅ | Reviewable `makemigrations` | emits files only; destructive changes guarded (ADR-0019) | — |
| M3-04 | P1 | ✅ | Validators and `clean()` shared by admin and REST | field-level 422s; `validators.rs` | — |
| M3-05 | P1 | ✅ | REST limit/offset and cursor pagination | boundary tests; OpenAPI params | — |
| M3-06 | P1 | ✅ | REST related-object expansion (`include=`) | batched; hostile names rejected; `related.rs` | — |
| M3-07 | P1 | ✅ | Admin list: range/multi-value filters, FTS, column chooser | injection regressions; Playwright | — |
| M3-08 | P1 | ✅ | Atomic bounded bulk update/delete (admin + REST) | per-row ETag/permission/audit; all-or-nothing | — |
| M3-09 | P2 | ✅ | Bounded streaming CSV/JSON export | View-guarded; 10 000 cap with `X-Caravel-Truncated`; RFC 4180 | — |
| M3-10 | P2 | ✅ | `If-None-Match` → 304 | admin and REST retrieve | — |
| M3-11 | P2 | ✅ | Groups and row-level permission hook | ADR-0020; `notes` demo on both surfaces | — |

## M4 — Beyond one box: identity, distribution, operations 🔧

Order of attack recommended in the roadmap: M4-10 → M4-01 → M4-20. The M3 follow-ups (M4-30…32) need no decision and
can be picked up at any time.

### Identity (ADR-0021, `caravel-auth`)

| ID | P | Status | Task | Done when | Needs |
|---|---|---|---|---|---|
| M4-01 | P0 | ✅ | Accept [ADR-0021](adr/0021-auth-crate.md) and create `caravel-auth` (ninth crate) | ADR status Accepted; AGENTS.md says nine crates; crate graph `auth → core, http, orm`; `admin → auth`; `rest` unchanged | approval |
| M4-02 | P0 | ✅ | Move accounts, sessions, grants and groups into `caravel-auth` without renaming any applied migration | the admin's tests pass unchanged; migration names identical; `cargo tree` shows `rest` does not depend on `admin` or `auth` | M4-01 |
| M4-03 | P0 | ✅ | `is_staff` flag; non-staff accounts cannot reach `/admin/` | existing users migrated as staff; 403 for non-staff with a valid session; CLI `createuser --staff` | M4-02 |
| M4-04 | P0 | ✅ | REST bearer / API-key tokens behind `Authenticator` | token = random 256-bit secret, stored as SHA-256; prefix for lookup; expiry; revocation takes effect on the next request; issuance audited and rate-limited; CSRF not required for bearer requests; hostile cases (truncated, replayed after revoke, other user's token, token of a deactivated user) on both databases | M4-02 |
| M4-05 | P1 | ✅ | Token management in the admin UI and CLI (`createtoken`, `revoketoken`, list) | secret shown once; audit entries; Playwright | M4-04 |
| M4-06 | P1 | ✅ | Optional TOTP second factor (RFC 6238) | enrolment confirmed with a valid code before activation; hashed recovery codes; login becomes a two-step flow with a short-lived pre-auth state; rate-limited; replay of a used code rejected; e2e | M4-02 |
| M4-07 | P1 | ✅ | Account recovery: admin-issued single-use reset links | token hashed, expires, single use; audited; email delivery is M5-13 | M4-02 |
| M4-08 | P2 | ✅ | Session management UI (list and revoke own sessions) | revoked session is a 401 on its next request | M4-02 |

> **M4-06 (TOTP)** was deferred on 2026-12-23 and taken up again on 2026-12-29. Disabling needs a code as well as the
> password, which is stricter than ADR-0021 first said.

### Distribution and release (ADR-0022)

| ID | P | Status | Task | Done when | Needs |
|---|---|---|---|---|---|
| M4-10 | P0 | ✅ | Accept [ADR-0022](adr/0022-release-and-publication.md) | status Accepted; version and MSRV policy written into `CONTRIBUTING.md` | approval |
| M4-11 | P0 | ✅ | `caravel-admin` package includes `frontend/dist`; `cargo package --list` proves it | a release workflow builds the UI before `cargo publish --dry-run`; packaging fails if `dist/index.html` is missing | M4-10 |
| M4-12 | P0 | ⏸ | Publish the ten crates in lockstep; `cargo install caravel-cli` | `caravel new demo` (no `--framework-path`) compiles, migrates and serves on a clean machine; `scaffold_e2e` gains a registry-mode variant | M4-11 |
| M4-13 | P1 | ⏸ | `v0.1.0`: tag, CHANGELOG section, GitHub Release with CLI binaries (Linux x86_64/aarch64, macOS) and build-provenance attestations | release workflow green; `SECURITY.md` names the supported version | M4-12 |
| M4-14 | P1 | ⏸ | Security advisory process | GitHub private reporting enabled; RustSec advisory template; documented in `SECURITY.md` | M4-10 |
| M4-15 | P2 | ✅ | Generated TypeScript client exercised in CI | client generated from the exported document calls the blog API in a test (`examples/blog-client`, SQLite) | — |

> **M4-11's "packaging fails if `dist/index.html` is missing"** is enforced by the workflow, not by cargo (verified
> 2026-12-23): `cargo package` verifies with a *debug* build, so the release-only `build.rs` guard never fires during
> packaging. `.github/workflows/release.yml` builds the UI, asserts `frontend/dist/index.html`, proves
> `cargo package --list` carries it, and publishes the ten crates in dependency order (ADR-0022 amended).

### Operations (ADR-0023 and ADR-0012 follow-up)

| ID | P | Status | Task | Done when | Needs |
|---|---|---|---|---|---|
| M4-20 | P1 | ✅ | Accept [ADR-0023](adr/0023-scheduler-and-jobs-dashboard.md) | status Accepted | approval |
| M4-21 | P1 | ✅ | Declared cron-style schedules for application jobs | one enqueue per tick across N worker instances (Redis lock), tested with two workers; missed ticks are not replayed; built-in purge/prune jobs move onto it | M4-20 |
| M4-22 | P1 | ✅ | Jobs dashboard in the admin (queues, recent runs, failures); superuser retry/cancel | permission guard; `If-Match` on mutations; audit rows; SQLite + PostgreSQL + real Redis; Playwright | M4-21 |
| M4-23 | P1 | ✅ | TLS to Redis (`rediss://`) | `redis` crate TLS feature (rustls, system trust store); smoke against a TLS Redis in CI; plaintext `redis://` unchanged — left unrestricted rather than loopback-only, since a bind restriction would contradict ADR-0012's private-network guidance | — |
| M4-24 | P2 | ⬜ | MySQL / MariaDB | full suite on a third backend; `CARAVEL_TEST_DATABASE_URL=mysql://`; integer-width and FTS strategies documented | ADR |
| M4-25 | P2 | ✅ | Benchmarks: authenticated admin API vs an equivalent Django admin; PostgreSQL; write-heavy | `bench/run.sh` variants; numbers only with `environment.txt` | — |

### M3 follow-ups (no decision needed)

| ID | P | Status | Task | Done when | Needs |
|---|---|---|---|---|---|
| M4-30 | P1 | ✅ | Group management in the admin UI (create, delete, grant/revoke, membership) | superuser-only `/groups` API with `If-Match` and transactional audit; 401/403/404 matrix and hostile cases in `security.rs` on both databases; Playwright `m4-groups.spec.ts` | — |
| M4-31 | P1 | ✅ | Request-context create hook (derive ownership server-side; `RowPolicy` on create) | `RowPolicy::on_create` runs with the caller on admin and REST creates; blog notes refuse a foreign `owner_id` with 422 on both surfaces (`row_policy.rs`, both databases); override, validators-after-hook and superuser bypass in `orm/tests/crud.rs` | — |
| M4-32 | P2 | ✅ | Nested relation writes (explicit allowlist per resource; never implicit) | hostile nested bodies rejected; audit per row; both databases | — |
| M4-33 | P2 | ✅ | `HEAD`/`OPTIONS` and `Accept` negotiation for REST | documented in OpenAPI; 406 for unsupported `Accept` (`routing.rs`, `openapi.rs`, blog `rest.rs`, both databases). JSON stays the only built-in representation | — |

## M5 — Application layer 🔧

| ID | P | Status | Task | Done when | Needs |
|---|---|---|---|---|---|
| M5-01 | P0 | ✅ | Accept [ADR-0024](adr/0024-templates-and-forms.md) (engine, crate) | status Accepted | approval |
| M5-02 | P0 | ✅ | Templates: autoescaped, embedded in the binary, hot-reloaded in debug; `Template` responder with the base layers and CSP | XSS probes escaped; template errors never reach the client; blog gets a public HTML index and post page | M5-01 |
| M5-03 | P0 | ✅ | Forms: typed fields, CSRF, `ValidationErrors` rendering, re-display with errors | hostile input (oversized, wrong types, CSRF missing) tested through the real router | M5-02 |
| M5-04 | P1 | ✅ | Static files: embedded, content-hashed names, cache headers | served without Node; CSP unchanged | M5-02 |
| M5-05 | P1 | ✅ | Email backend: `Mailer`, in-memory test backend, SMTP with TLS (`smtp` feature) | messages captured in tests; the SMTP dialogue, TLS and timeouts tested against an in-process server (no real-server smoke test) | — |
| M5-06 | P1 | ✅ | Cache abstraction (in-memory + Redis) with explicit keys and TTLs | both backends tested; no caching of permissioned data by default | — |
| M5-07 | P1 | ✅ | Typed settings: environment + file, validated at startup | misconfiguration fails fast with a clear message, never a panic at request time | — |
| M5-08 | P1 | ⬜ | i18n: message catalogs for admin UI and validation messages | e2e in two locales; untranslated keys fail CI | ADR |
| M5-09 | P2 | ⬜ | Signals/events (in-process, typed) | ADR; no global registries | ADR |
| M5-10 | P2 | ⬜ | WebSocket live updates in the admin | ADR; auth and CSP covered | ADR |
| M5-11 | P2 | ✅ | Fixtures and factories for tests | `docs/development.md`; blog tests use them | — |
| M5-13 | P1 | ✅ | Account recovery by email (follow-up of M4-07), with an optional address per account ([ADR-0029](adr/0029-accounts-on-public-pages.md)) | single-use link mailed on request; no account enumeration; rate-limited | — |
| M5-14 | P1 | ✅ | Accounts on public pages ([ADR-0029](adr/0029-accounts-on-public-pages.md)): sign-in and sign-out that non-staff accounts can use, and a session that survives arriving from another site | non-staff can end their session; an external link does not lead to a 403 on the first form | — |
| M5-15 | P1 | ✅ | Image and file fields, media storage, uploads in the admin and REST ([ADR-0028](adr/0028-media-files-and-uploads.md)) | content checked against the type; size limits; `If-Match` and audit; upload from Swagger UI; hostile cases on both databases | — |
| M5-12 | P2 | ✅ | Hot reload for `runserver`; richer scaffolding | documented | — |

## M6 — Stable 1.0 ⬜

| ID | P | Status | Task | Done when | Needs |
|---|---|---|---|---|---|
| M6-01 | P0 | ✅ | Public API review and freeze; deprecation policy | `#[non_exhaustive]`/sealed where needed; `cargo semver-checks` in CI | — |
| M6-02 | P0 | ✅ | Independent security review of admin, REST and auth | findings fixed or documented in `known-issues.md` | M4-04 |
| M6-03 | P1 | ⏸ | Field-level permissions and time-limited grants | both surfaces; matrix tests | [ADR-0025](adr/0025-field-permissions-and-time-limited-grants.md) (Accepted); starts after M4-13 |
| M6-04 | P1 | ✅ | Composite / application-assigned primary keys: documented as not supported | decision recorded | [ADR-0026](adr/0026-composite-and-app-assigned-primary-keys.md) (Accepted) |
| M6-05 | P1 | ⏸ | Plugin points: admin pages, CLI subcommands, REST authenticators (explicit registration) | no `inventory`/`linkme`; example plugin in the repo | [ADR-0027](adr/0027-plugin-points.md) (Proposed); waits until someone needs plugins |
| M6-06 | P1 | ✅ | Performance: `COUNT(*)` strategy for large tables; server-side export cursors; FTS relevance ranking | measured with `bench/run.sh` before and after | — |
| M6-07 | P2 | ⬜ | Support policy and release cadence | `SECURITY.md` and `CONTRIBUTING.md` | M4-13 |

## Backlog (small, any time)

| ID | Task | Done when |
|---|---|---|
| B-01 | ✅ `check_schema` sees CHECK constraints and triggers | documented limitation removed from `features.md` |
| B-02 | ✅ Replace the two `ignore`d doctests with compiled examples | `cargo test --doc` runs them |
| B-03 | ✅ Audit page: filter by actor, model, action, time range | allowlisted; both databases |
| B-04 | ✅ Admin "select all matching" across pages for bulk operations (still bounded) | bound enforced server-side; e2e |
| B-05 | ✅ Merge assistance after an `If-Match` conflict in the UI | e2e `x-conflicts.spec.ts` extended |
| B-06 | ✅ (2026-12-30) PostgreSQL 16 and 18 legs in CI | matrix green |
| B-07 | ✅ (2026-12-30) Windows build and smoke | `requirements.md` updated |

## Cross-cutting, every milestone

* Keep the SQLite + PostgreSQL matrix green and CI failing on skipped service tests.
* Update `docs/features.md`, `docs/known-issues.md`, `docs/roadmap.md`, this file and the CHANGELOG with each task; mark
  unimplemented syntax as proposed.
* No new procedural macro without compile-pass/compile-fail tests and an ADR (ADR-0016 applies to REST derives).
* Run `python3 scripts/check-workflows.py` before pushing a workflow change.
