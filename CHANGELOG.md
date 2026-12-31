# Changelog

All notable changes to this project are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow [SemVer](https://semver.org/) once
releases begin.

## [Unreleased]

Nothing has been released. Everything below is on `main`.

### Added — accounts on public pages, password recovery by email (2026-12-31)

* M5-14: `caravel_web::AccountPages` and `AdminSite::accounts()` give an application sign-in and sign-out pages for every account, staff or
  not, with two-factor login. Attempts share the admin's limits. New trait: `caravel_http::Accounts` (ADR-0029).
* M5-13: accounts have an optional email address (admin, `PUT /admin/api/account/email`, `--email` and `setemail` on the command
  line). With a mail server configured, `/accounts/forgot-password` mails a link that works once, for an hour.
* **Changed:** the session cookie is `SameSite=Lax` instead of `Strict`, so people who arrive through a link stay signed in. Check that no
  `GET` route of yours changes anything.
* **Changed:** `POST /admin/api/logout` works for accounts without `is_staff`. A new password or address ends outstanding reset links.
  The trace span of the base layers no longer contains the query string.
* Run `migrate` before the new binary (`m20260108_000000_caravel_auth_account_email`).
* **Blog example:** `router` takes an `Option<PasswordResetMail>`; new settings `BLOG_PUBLIC_URL` and `BLOG_SMTP__*`.
* M6-04: composite and application-assigned primary keys are documented as not supported, with the workaround (ADR-0026).

### Fixed (2026-12-30)

* `caravel new` on Windows wrote the framework's path with backslashes into `Cargo.toml`, which Cargo cannot read.
* `caravel_web` compiles without a warning in release builds, and `TestDatabase` opens its SQLite file on Windows.

### Added — files, images and uploads (2026-12-29)

* `#[admin(image)]` and `#[admin(file, accept = "…")]` on `Option<String>` fields (ADR-0028). The admin form and the REST API get
  upload, download and removal, with a file picker in Swagger UI. Content is checked against the extension, size is limited per
  field, writes need `If-Match` and are audited. Files go to a media directory (`LocalStorage`) or your own `Storage`.
  Guide: `docs/media.md`.
* New: `caravel_http::media`, `apply_base_layers_with_uploads`, `AdminSite::with_media`, `ViewSet::media`,
  `ModelAdapter::set_file_in` (defaulted). A model with file fields and no storage is an error at start-up.
* **Blog example:** posts have a `cover` and an `attachment` (migration `m20261229_000000_add_post_files`; run `migrate` before the new
  binary), `BLOG_MEDIA_DIR` names the directory, and `admin_site` and `rest_api` take the storage as an argument.

### Added — static files, `runserver --reload`, a fuller new project (2026-12-29)

* M5-04: `caravel_web::StaticFiles` serves files embedded in the binary below `/static/`. `{{ static("site.css") }}` gives an address
  with a hash of the content, which browsers keep for a year. The blog uses it. Guide: `docs/web.md`.
* M5-12: `caravel runserver --reload` rebuilds and restarts the server when a file of the project changes (Linux, macOS).
* M5-12: `caravel new` also creates a public page with a template and stylesheet, typed settings and a test.
* `caravel startapp` refuses the name of an existing `src/<name>.rs`.

### Added — two-factor login (2026-12-29)

* M4-06: optional per account, with authenticator apps (RFC 6238) and ten single-use recovery codes. Login then takes two steps.
  Codes cannot be replayed, attempts are limited per account and address, and everything is audited. Superusers can reset it in
  the admin and with `resettotp`. New settings `AdminConfig::totp_enabled` and `totp_issuer`.
* Run `migrate` before the new binary (`m20260107_000000_caravel_auth_totp`). Secrets are stored in plaintext. Bearer tokens
  are unaffected.

### Added — admin: audit filters, bulk operations on every match, merging after a conflict (2026-12-29)

* B-03: the audit log filters by username, model, event and time range.
* B-04: *Select all N matching* for bulk update and delete, at most 100 records. The server counts the set and refuses the write
  if it changed since (`/records/bulk/matching`, ETag and `If-Match`).
* B-05: after a conflict the form compares your version with the saved one, field by field, and merges them.
* B-01: `caravel_orm::check_table_rules` reports `CHECK` constraints and triggers that the application did not declare.

### Documentation (2026-12-30)

* The tutorial has a new Part 7 (cover images and a public page) and covers `--reload`, merging after a conflict, audit filters and
  two-factor login. Fixed: Part 5 created accounts without `--staff`, which the admin refuses. Screenshots are taken from the
  application the tutorial builds (`e2e/tools/tutorial-screenshots.mjs`).

### Added — measurements and platforms (2026-12-29)

* M4-25: `bench/admin.sh` compares the signed-in admin with an equivalent Django admin on SQLite and PostgreSQL. Results, including where
  Caravel is slower, are in `bench/README.md`.
* B-06, B-07: CI also runs PostgreSQL 16 and 18, and the SQLite suite and release binary on Windows.

### Fixed — admin (2026-12-29)

* Saving a record no longer drops the seconds of date-times that were not edited.
* A NUL character or a huge page number in the audit log's query is a 400 instead of a 500.
* PostgreSQL 18 reports a refused `RESTRICT` delete with another error code; it is a 422 there too.

### Added — email and an application cache (2026-12-27)

* M5-05: `caravel_core::mail` — a validated `MailMessage`, the object-safe `Mailer` trait, `MemoryMailer` for tests, and
  `SmtpMailer` behind the `smtp` cargo feature (implicit TLS or required STARTTLS, always verified; plaintext only to
  loopback). Guide: `docs/email.md`. Recovery by email is a task of its own (M5-13).
* M5-06: `caravel_http::cache` — an object-safe `Cache` trait with bounded in-memory and Redis backends, and typed JSON access
  with a single-flight `get_or_compute`. Keys are unambiguous whatever their parts contain and every entry needs a lifetime. An
  unreachable cache is a miss, never a failed request. Nothing in the framework uses it by default. Guide: `docs/cache.md`.

### Added — HTML pages and forms (2026-12-27)

* M5-02, M5-03: `caravel-web`, the tenth crate (ADR-0024): embedded MiniJinja templates that escape by default, pages that know their
  caller, and forms with the session's CSRF token, field errors and re-display. Guide: `docs/web.md`.
* The blog has a public index, post pages and comments (new migration `m20261227_000000_create_comment`).
* `caravel_http`: `origin_allowed`, `is_cross_site`, and `Principal::csrf_token` (never in `Debug` output).
* **Behaviour changes:** the blog's `/` is the index instead of a redirect to `/admin/`; 408 and 413 responses now carry the
  security headers.

### Added — factories and fixtures for tests (2026-12-27)

* M5-11: `caravel_orm::testing` gains `Factory` (valid rows from explicit defaults with per-test changes) and `Fixtures` (rows
  from a JSON file of at most 1 MiB into explicitly registered models, in one transaction; errors name the entry). Both keep
  PostgreSQL sequences correct after explicit ids. Fixtures cannot write accounts, sessions, grants, tokens or the audit log.
  Guide: `docs/development.md`.

### Added — typed application settings (2026-12-27)

* M5-07: `caravel_core::settings` (also `caravel_cli::settings`) loads an application's serde struct from an optional TOML
  file and prefixed environment variables, with a validation hook. All problems are reported together with the setting and
  its source, never the value; unknown keys and variables are errors. `Secret` hides a string from `Debug`, `Display` and
  serialization. The new `Project::startup` runs before `runserver` and `worker` open the database. Guide: `docs/settings.md`.
* **Behaviour change (blog example):** an unknown or empty `BLOG_API_DOCS` stops the server instead of meaning
  `authenticated`.

### Fixed — the Redis login limiter could stay on its fallback until a restart (2026-12-27)

* If Redis refused a reconnect for a reason other than I/O (still loading its data after a restart, a changed password), the
  connection manager repeated that answer forever, and the limiter kept counting per process instead of across instances. It now
  opens a new connection. Reproduced with a Redis URL naming a database other than 0.

### Added — bearer tokens in the REST OpenAPI document (2026-12-27)

* Bearer tokens worked on every REST operation but the document did not say so. It now declares a `bearerToken` scheme as an
  alternative wherever the session is accepted, if the authenticator reports the new `Authenticator::accepts_bearer()`
  (default `false`, so existing implementations are unaffected). The 400 for sending both credentials has a clearer message.

### Added — generated TypeScript client, exercised in CI (2026-12-27)

* M4-15: `examples/blog-client` generates types from the exported OpenAPI document (`openapi-typescript`) and calls the
  release binary with them (`openapi-fetch`) using bearer tokens. CI fails if the document stops describing the server or if a
  request it forbids (missing `If-Match`, unknown filter, missing or read-only field) starts to compile.

### Added — REST `HEAD`, `OPTIONS` and `Accept` negotiation (2026-12-27)

* M4-33: `OPTIONS` on a REST route answers 204 with `Allow` (no credentials, no query) and 405 carries the same list. A
  request whose `Accept` excludes every media type the operation documents is refused with a 406 Problem
  (`RestError::NotAcceptable`) before the handler runs. Both are derived from the registered OpenAPI operations and
  documented there. **Behaviour change:** such requests used to receive JSON anyway, and `OPTIONS` used to be a 405;
  function-based views are held to the `content_type` their `#[utoipa::path]` declares.

### Fixed — two ways around a REST `RouteLimit` (2026-12-27)

* `HEAD` runs the `GET` handler but was not counted: it now spends the `GET` budget.
* A limit on the API root (`path: "/"`) passed validation but never matched a request; it is now enforced.

### Added — performance trio: cached totals, streaming export, FTS ranking (2026-12-24)

* M6-06, measured with `bench/run.sh` before and after (SQLite file, 10 000 rows, 64 connections; matched parameters, raw
  runs in `bench/results/`):
  * **Cached list totals.** `caravel_core::CountCache` — an in-process TTL cache (default 1 s, 256 query shapes) keyed by
    model, caller row-policy identity, search term and filters; paging and ordering stay out of the key so repeated queries
    hit. Admin and REST list totals go through it; framework writes invalidate the model's entries after commit. Bounded
    staleness by design: concurrent writes, writes from other processes and direct SQL can leave a `total` stale for up to
    the TTL (per node in a multi-process deployment); transactional `*_in` writes invalidate *before* the caller's commit
    (a rollback costs a spurious re-measure, never a wrong total). Authenticated list: **281 → 1,284–1,314 req/s** (p50 230 →
    ≈ 44 ms at 64 connections, two matched runs).
  * **Streaming export.** `GET /models/{slug}/export` streams the row set from the database (sea-orm's `stream` feature, one
    record per body chunk) instead of materializing it: peak RSS drops 86 → 27 MB at the default single-connection SQLite
    pool, and with `CARAVEL_DB_MAX_CONNECTIONS=8` throughput improves 36 → 40 req/s (RSS 205 → 43 MB). The trade is that a
    stream holds one pooled connection for the body's life — at pool=1 that lowers export throughput (29 → 23 req/s); raise
    the pool for export-heavy deployments (`docs/known-issues.md`).
  * **FTS relevance ranking.** Admin list search over a model with a full-text index ranks by relevance unless the client
    asks for an explicit sort (SQLite: bm25 via a JOIN on the FTS table; PostgreSQL: `ts_rank` / `phraseto_tsquery`, term
    bound as a parameter). Exports keep the deterministic query order. Throughput is flat (1,843 → 1,830 req/s): ranking is
    the functional gain, not a speed one.
  * Hostile cases (exact totals after writes, cache-key separation incl. filter-order invariance and row-policy identity
    scoping, ranking vs explicit sort, export order, hostile search terms) are tested on SQLite and PostgreSQL
    (`examples/blog/tests/perf.rs`); the framework query-count contracts were updated to the cache reality (cold list = 2
    SELECTs, warm repeat = 1).

### Security — independent audit findings (2026-12-24)

* M6-02: three independent audits of the admin, auth and REST/ORM surfaces found **no confirmed vulnerabilities**;
  every hardening finding is addressed:
  * The `current_password` verification in `PUT /admin/api/account/password` is now rate-limited per account —
    the same budget and window as login, keyed by user id, cleared on success. A stolen session can no longer act
    as an unlimited Argon2id-verification oracle (hostile test added in `examples/blog/tests/security.rs`).
  * REST `Contains`/`StartsWith` filters fail closed: a predicate whose value is not a string is rejected (400)
    instead of being silently dropped. Unreachable through the request path under the current op/kind gating, but
    the silent-broadening direction is now structurally impossible (`ParsedQuery::filter` returns `Result`).
  * JSON numbers that are not integers (`1.5`, `1e30`) in filter values and write payloads are rejected with
    `AdapterError::BadRequest` instead of binding as SQL `NULL` (which silently emptied result sets).
    `caravel_orm::unchanged` now returns `Result` to propagate this; unreachable from client input (server-rendered
    records, DTO-typed payloads), but the fail-closed direction is enforced at the boundary.
  * Foreign-key violation classification is unified: `caravel_orm::is_foreign_key_violation` is exported and is
    the single classifier used by both surfaces (the REST layer's private duplicate is gone), so the two backends
    can no longer drift apart by accident.
  * The CSRF-at-rest asymmetry (session tokens hashed, CSRF tokens plaintext) is documented as deliberate in
    `docs/security.md` and `docs/known-issues.md`: a CSRF token is not a bearer credential — it authenticates
    nothing without the HttpOnly session cookie, which the database never holds.

### Added — public API freeze and deprecation policy (2026-12-23)

* M6-01: the public API surface is audited and frozen. Every open enum is `#[non_exhaustive]`: all error types
  (`AdapterError`, `ApiError`, `BindError`, `RestError`, `BuildError`, `AuthError`, `TokenError`, `GroupError`,
  `ResetError`, `PermissionError`, `CliError`, `ScaffoldError`, `RegisterError`, `TaskError`, `CronError`), the
  field/filter vocabulary (`FieldKind`, `FilterOperator`, `FilterOp`), the permission vocabulary (`Action`,
  `Grant`, `Operation`) and the CLI commands (`Command`, `OpenapiCommand`). Adding a variant to one of these is a
  minor release; downstream matches must carry wildcard arms (every cross-crate match in the repository does).
  Closed enums (`SortDirection`, `RowOp`, `PayloadMode`, `Patch`, `IfMatch`, `TrailingSlash`, `DocsAccess`,
  `Scope`) stay exhaustive by design. `AdminConfig` is `#[non_exhaustive]`: build it with
  `AdminConfig::default()` and set the fields. Extension-point traits (`ModelAdapter`, `RowPolicy`,
  `Authenticator`, `AuditSink`, `RateLimit`, `Project`, `AdminModel`, `Validate`, `Permission`, `ModelResource`,
  `Pagination`, `ActionInput`, `ActionOutput`) stay open seams; the full policy is in CONTRIBUTING.md. CI gained a
  `semver` job running `cargo semver-checks` against the latest `v*` tag (it skips until the first release tag
  exists).

### Added — nested relation writes (2026-12-23)

* A parent model may declare child records it accepts in the create body with the repeatable struct attribute
  `#[admin(nested = "child_slug")]` (task M4-32; ADR-0003 amendment). The wire key is the child's registered
  slug; undeclared keys stay unknown-field rejections, so nested writes are explicit, never implicit. Slugs are
  validated at derive time (lowercase ASCII `[a-z0-9_-]`, no duplicates) with trybuild coverage.
* `POST /admin/api/models/{parent}` accepts `{"child_slug": [ {…}, … ]}` at the top level of the body only
  (depth 1), create-only (`PUT`/`PATCH` reject the key as unknown), bounded to 100 objects per relation (the bulk
  bound); a wrong shape is a 422 keyed by the child's slug. Parent and children are created in one transaction on
  SQLite and PostgreSQL, with one audit entry per row. The parent's primary key is injected into the child's
  foreign-key field, overwriting any client-supplied value; a child with no FK field pointing at the parent is a
  server misconfiguration (500, logged). Each child passes the same `model()` guard — 404 unregistered or
  unviewable, 403 viewable but not addable — checked before the transaction opens, so a rejected body leaves no
  trace. The OpenAPI create schema documents the nested arrays (without the injected FK); updates do not.
  REST DTOs remain application-owned.

### Changed — `makemigrations` registers its file (2026-12-23)

* `makemigrations` adds the migration to `src/migrator.rs` (ADR-0019 amendment). A migrator that no longer has the
  scaffolded shape is left alone and the lines are printed; guarded review files are never registered.
* It now refuses to run while migrations are pending, so it cannot generate the same change twice. Run `migrate` first.

### Added — own-session management (2026-12-23)

* Session self-service (task M4-08): every staff account lists and revokes **its own** sessions, through the admin API
  (`GET /admin/api/sessions`, `GET/DELETE /admin/api/sessions/{id}`) and the new "My sessions" page in the admin UI.
  The list is own-sessions-only, oldest first, with a `current` flag on the row the calling request authenticated
  with; another account's session id is a **404** (existence is not revealed), exactly like the model surface. The
  lifecycle view never contains the session secret or the CSRF token. `DELETE /sessions/{id}` requires `If-Match`
  (428 without, 400 malformed, 412 stale, as everywhere) and writes its `session_revoked` audit row (`detail.before` =
  the revoked row) in the same transaction. Revoking a session makes it a **401 on its very next request** on both
  SQLite and PostgreSQL; revoking your *current* session signs you out of the UI immediately. No new migration: the
  endpoint reads and destroys `admin_sessions` rows the login flow already writes.

### Changed — packaging and the release workflow (2026-12-23)

* Distribution groundwork (task M4-11, ADR-0022): the `caravel-admin` package includes `frontend/dist` and its
  integration tests via `package.include` — `cargo package --list` proves the gitignored dist files ship even though
  they are not committed. Internal path dependencies now carry version requirements, as packaging needs to resolve
  them. ADR-0022 is **amended** with what packaging actually enforces: `cargo package` verifies with a *debug* build,
  so the release-only `build.rs` guard never fires during packaging. The new `.github/workflows/release.yml` (tag
  `v*` only) builds the UI, asserts `frontend/dist/index.html`, proves the packaged crate carries it, and publishes the
  nine crates in internal-dependency order (`core`, `macros`, `http`, `orm`, `auth`, `admin`, `tasks`, `rest`, `cli`) —
  a fresh version of an unpublished internal dependency can never resolve from the registry, so "dry-run everything
  first" is impossible for the first release of a version.

### Added — admin-issued single-use password-reset tokens (2026-12-23)

* Account recovery (task M4-07): a superuser can issue a single-use password-reset token for an account
  (`POST /admin/api/password-resets`, or the new CLI command `resetpassword`). The token is a 256-bit secret presented
  as `cr_…`; only its SHA-256 is stored (`auth_password_resets`, migration
  `m20260106_000000_caravel_auth_password_resets`), it expires one hour after issuance (server-fixed, not
  configurable), and it is redeemed exactly once — a conditional UPDATE is the single-use guarantee on both SQLite and
  PostgreSQL, so concurrent exchanges leave one winner. Issuance supersedes the account's outstanding tokens, and an
  inactive or unknown owner is refused (same generic answer either way). The exchange endpoint (`POST
  /admin/api/reset-password`) is public by design — it *is* the credential — and carries an Origin check and a
  per-address rate limit; invalid, expired, already-used and forged tokens all receive one generic 400, so it is not an
  oracle for account existence. A rejected new password does not consume the token (validated before the claim). A
  successful exchange replaces the password and destroys every session of the account, in the same transaction as the
  `password_reset` audit row (detail `{"via":"reset_token"}` distinguishes it from a superuser's direct reset). Email
  delivery of the token arrives with M5-03; until then the token travels out of band. There is no UI surface yet.

### Added — bearer / API-key tokens for REST (2026-12-23)

* REST clients can authenticate with a bearer token (`Authorization: Bearer cv_…`, task M4-04, ADR-0021): 256 random
  bits, stored as only an 8-character lookup prefix (indexed, non-unique) and the SHA-256 of the whole secret, so a
  stolen database hands out no credentials. The secret is shown exactly once, at issuance. A token acts **as its owner**:
  the owner's grants, groups, `is_staff` and `is_active` are re-read on every request, tokens never widen authority, and
  deactivating an account stops its tokens on the next request. Expiry is absolute; revocation is effective immediately
  (idempotent re-revoke keeps the original `revoked_at`). Failed lookups are rate-limited per client address (the login
  limiter's budget), as is issuance; use-after-expiry is audited (`token_expired_use`), use-after-revocation is not.
* Superusers manage tokens over the admin API: `GET/POST /admin/api/tokens`, `GET/DELETE /admin/api/tokens/{id}` (session
  auth, `If-Match` on DELETE, audit rows in the same transaction: `token_created`, `token_revoked`). The CLI commands and
  the React UI are M4-05. Migration `m20260105_000000_caravel_auth_tokens` adds `auth_tokens` (new stable name; applied
  names are never renamed).
* The composite authenticator (`caravel-admin`) rejects a request carrying **both** a bearer token and a session cookie
  (400) rather than guessing which to trust; bearer requests need no CSRF token or `Origin` check (they carry no ambient
  authority). The admin's own routes keep ignoring `Authorization` headers — `Authed` stays session-only — so bearer is
  purely the REST surface (`AdminSite::authenticator()` → `RestServices`). Hostile cases (truncated secret, replay after
  revoke, another user's token, a deactivated owner's token) are tested on SQLite and PostgreSQL in
  `examples/blog/tests/tokens.rs`.

### Added — token management in the admin UI and CLI (2026-12-23)

* Bearer / API tokens are now manageable end to end (task M4-05): the admin UI gains a superuser-only **API
  tokens** page (list, create, revoke) whose create flow shows the plaintext secret exactly once — in the
  creation response, never again — and the project CLI gains `createtoken`, `revoketoken` and `tokens` commands
  (documented in `docs/cli.md`). CLI issuance prints the secret once and audits `token_created` /
  `token_revoked` as actor `cli`; revocation stays idempotent (an already-revoked token keeps its original
  `revoked_at` and adds no second audit row). Both surfaces refuse inactive owners: a token acts as its owner, and
  an inactive owner's tokens are rejected on every request. Playwright covers the superuser flow — secret shown
  once, a bearer token authenticates a REST request as its owner, revocation stops it on the very next request —
  and the non-superuser 403; `blog/tests/cli.rs` covers the CLI's exit codes and audit rows, on SQLite and
  PostgreSQL.

### Added — staff accounts gate `/admin/` (2026-12-23)

* `admin_users.is_staff` (M4-03, ADR-0021): a valid session belonging to a non-staff account is now a **403** on
  every admin route (`/admin/api/**`, including the jobs dashboard), while the account stays active and its grants
  keep working on the REST API — REST policies are unaffected by the flag. The gate lives in the `Authed` extractor,
  so every admin route is covered by construction; login itself remains open (and rate-limited) as before. Migration
  `m20260104_000000_caravel_admin_is_staff` adds the column fail-closed (`NOT NULL DEFAULT false`) and backfills
  existing rows to `true`: every account that existed before is an admin account, as it was. `createuser` gains
  `--staff` (without it the account gets 403 on `/admin/`); `createsuperuser` and accounts created through the admin
  UI are staff. `is_staff` is a creation-time decision for now — there is no UI/CLI command to flip it (see
  `docs/known-issues.md`).

### Changed — identity moved into `caravel-auth` (2026-12-22)

* Accounts, sessions, grants and groups now live in `crates/caravel-auth` (task M4-02): `caravel_auth::{auth,
  permissions, groups, migrations}`. `caravel-admin` consumes the crate and re-exports those modules, so every
  existing path (`caravel_admin::{auth, permissions, groups, migrations}`) keeps compiling and no consumer had to
  change. Migration names are byte-identical (`m2026…_caravel_admin_*`): applied names are persisted in user
  databases, and a fresh database records exactly the same strings. Table names and the session cookie are
  untouched. The cookie/CSRF request glue (`Authed`, `SessionAuthenticator`, login rate limiting) stays in
  `caravel-admin`, which owns the `/admin/` surface; bearer tokens and TOTP authenticators join `caravel-auth` in
  M4-04/M4-06. `caravel-rest` still depends on neither `admin` nor `auth` (verified with `cargo tree`). The
  workspace suite passes unchanged on SQLite and PostgreSQL.

### Added — TLS to Redis (2026-12-22)

* Redis connections can now be TLS (M4-23): `rediss://…` URLs work everywhere a `redis://…` URL is accepted — the login
  rate limiter, the jobs queue and `caravel worker`. The `redis` crate is built with its pure-Rust rustls backend (no
  OpenSSL system dependency); server certificates are verified against the system trust store, which honours
  `SSL_CERT_FILE`/`SSL_CERT_DIR`, so trusting a private CA is an environment matter, not a code one. Verification stays
  strict: the insecure `#insecure` mode is deliberately not compiled in, and an untrusted certificate fails the
  connection (the login limiter then degrades to its documented per-process fallback, never a lockout). Plaintext
  `redis://` is unchanged. Tested against a TLS Redis on every CI suite leg (Linux and macOS), including a hostile
  case: a `rediss://` client aimed at a plaintext server must not silently downgrade.

### Added — jobs dashboard retry/cancel (2026-12-22)

* The jobs dashboard (M4-22, second half) can now change job state: `POST /admin/api/jobs/retry` revives a dead
  run (resets `attempts`, re-enqueues it) and `DELETE /admin/api/jobs/runs` cancels a pending one (files it as
  `Killed`, still revivable by retry). Mutations require `If-Match` carrying the run's `version` — the hex of its
  canonical state string, served alongside each run — so a run that changed underneath the client fails with 412;
  428 without the header, 429 past 60 mutations per user per 15 minutes (shared budget, Redis-backed like the
  login limiters), and each mutation writes a best-effort audit row (`job_retry`/`job_cancel`). The admin UI offers
  retry on failed runs; cancel is API-only for now.
* The run-status taxonomy lost its phantom "retrying" category: apalis files every pushed job in the queue's
  `scheduled` set (the `active` list is transient staging), so "pending" now means the union of the two — every job
  waiting to run — and a failed run awaiting its retry backoff is pending as well; its `attempts` count is what
  tells the two apart.

### Added — read-only jobs dashboard (2026-12-20)

* `caravel_tasks::jobs::router(&config, schedules)` serves `GET /admin/api/jobs` (queue depth per state, registered
  workers, declared schedules with next tick) and `GET /admin/api/jobs/runs` (recent runs per status: attempts, duration,
  truncated error; payloads never returned), superusers only, plus a *Jobs* page in the admin UI (task M4-22, first half).
  `runserver` gains `--queue-namespace` (must match the workers'). The blog example mounts it. Tested against a real Redis
  (401/403/404 matrix, hostile queue names and pages) and in Playwright (CI's browser job now has a Redis service).
  Runs are read from apalis-redis 1.x's key layout.

### Added — extension point for API trees mounted in the admin (2026-12-14)

* `AdminSite::merge_api(router)` merges an extra API router that shares the admin's state into the admin's
  router, so it gets the admin's base layers and (through the now-exported `Authed` extractor) its session/CSRF
  authentication. `caravel_admin::if_match`, `Authed` and `AdminState` are public so such routers follow the
  admin's `If-Match` rules. `AdminConfig::queue_namespace` records the worker queue namespace, and
  `TaskContext::enqueue` stamps jobs with `enqueued_at`. This is groundwork for the jobs dashboard (M4-22),
  which now exists (see above).

### Added — declared cron schedules (2026-12-13)

* ADR-0023 is **Accepted** and the scheduler exists (tasks M4-20/M4-21): `Project::schedules()` declares
  five-field cron schedules in UTC (numeric syntax only, parsed at startup — an invalid expression is a startup
  error). Across all worker instances exactly one enqueue happens per tick, via a Redis lock keyed by schedule
  name and tick; missed ticks are not replayed. The built-in session purge and audit pruning move onto the same
  mechanism. **Breaking (pre-1.0):** `MaintenanceOptions` takes cron strings (`purge_sessions_cron`,
  `prune_audit_cron`) instead of `Duration` intervals, and schedules fire at minute boundaries rather than
  immediately at startup. The blog example declares a nightly digest (`0 3 * * *`).

### Added — `caravel-auth`, the ninth framework crate (2026-12-13)

* ADR-0021 is **Accepted** and `crates/caravel-auth` exists (task M4-01): the downward-only identity crate
  (`auth → core, http, orm`), consumed by `admin`; `rest` still depends on neither `admin` nor `auth`. The skeleton
  carries no identity code yet — accounts, sessions, grants and groups move into it unchanged, migration names
  included, in task M4-02. AGENTS.md and the architecture docs say nine crates.

### Changed — release policy accepted (2026-12-13)

* ADR-0022 (release and publication process) is **Accepted** (task M4-10): framework crates share one lockstep
  version and are published together; SemVer applies from `0.1.0` (breaking changes bump the minor while `0.x`); the
  MSRV may rise only in a minor release. The policy is written into `CONTRIBUTING.md`. Nothing is published yet —
  packaging (`caravel-admin` embedding `frontend/dist`) and the release workflow are the next tasks (M4-11…13).

### Added — row-policy create hook (2026-12-13)

* `RowPolicy::on_create` (task M4-31, amending ADR-0020): runs with the caller on every create, after field validation
  and before model validators and the insert, and may derive editable values (an owner) or reject the request with
  field errors. **Breaking:** `ModelAdapter::create` / `create_in` now take a `RowCaller`. REST resources opt in with
  `ModelResource::row_policy()`. Superusers bypass the hook. The blog's notes now refuse a foreign `owner_id` from
  non-superusers with 422 on the admin and REST, tested on SQLite and PostgreSQL.

### Changed — M2 closed (2026-12-13)

* GitHub CI is green on all seven jobs, including the Rust 1.98 and macOS legs, for the first time since 2026-12-09.

### Added — group management in the admin (2026-12-13)

* Superuser-only `GET/POST /admin/api/groups` and `GET/PUT/DELETE /admin/api/groups/{id}` (task M4-30, the ADR-0020
  follow-up). `PUT` replaces a group's grants and members together under `If-Match`; grants must name a registered
  model and a known action, members must be existing accounts; `DELETE` removes memberships and grants explicitly in
  the same transaction. Every write commits its audit row (`group_created`, `group_updated`, `group_deleted`) in the
  same transaction. The admin UI gains a *Groups* page (`#/_/groups`). Covered by the 401/403/404 matrix with hostile
  names and bodies on SQLite and PostgreSQL, the OpenAPI route check, and a Playwright spec.
* Fixed the accounts browser test, which had been failing since the `notes` model arrived (two models made the plain
  `view` checkbox label ambiguous): each model's permission block is now a labelled fieldset in the user and group
  dialogs, and the tests scope their locators to it.

### Fixed — CI workflow (2026-12-13)

* `.github/workflows/ci.yml` was not valid YAML since 2026-12-09 (an unquoted `: ` inside a step name), so GitHub
  recorded every push as a zero-job failure and no test ran there for sixteen commits; all of that work was verified
  locally on SQLite and PostgreSQL. Quoted the step name and added `scripts/check-workflows.py`, a strict parser for
  the workflow files (duplicate keys, tabs, missing jobs/steps) to run before pushing. The repaired workflow is
  unverified until the next push is green.

### Changed — roadmap, task list and proposed ADRs (2026-12-13)

* Rewrote `docs/roadmap.md` around milestones M1–M6 with exit criteria and the decisions each one needs; moved the
  task backlog out of `feats.md` into `docs/tasks.md` with stable IDs, priorities, acceptance criteria and blocking
  decisions; corrected stale status lines (groups/export done, MFA and bearer auth in M4, benchmark anomaly explained,
  CI status).
* Added four **Proposed** ADRs as preparation for M4/M5 — none is approved and none changes the eight-crate rule yet:
  ADR-0021 (`caravel-auth`: non-staff accounts, bearer tokens, TOTP, recovery), ADR-0022 (release and publication
  process), ADR-0023 (cron-style schedules and a jobs dashboard), ADR-0024 (templates and forms, `caravel-web`).

### Added — groups and row-level permissions (2026-12-13)

* Added groups (ADR-0020): named bundles of `(model, action)` grants in admin-owned tables
  (`m20260103_000000_caravel_admin_groups`). Effective permissions are superuser ∪ direct ∪ the union of member
  groups' grants, merged in the single `Permissions::load` seam, so grants take effect on the member's very next
  request. CLI-managed (`creategroup`, `deletegroup`, `groupgrant`, `grouprevoke`, `addgroup`, `removegroup`, all
  audited); `permissions --username` now shows provenance (`(direct)` / `(via groups)`). `deletegroup` removes
  memberships and grants explicitly in one transaction rather than relying on foreign-key cascades.
* Added the row-level permission hook: `caravel-core` gains `RowPolicy`/`RowCaller`/`RowOp`, every `ModelAdapter`
  method that touches existing rows takes a `RowCaller`, and `SeaAdapter::with_row_policy` enforces the policy — reads
  AND the condition into the SELECT (pagination and `total` stay correct), mutations add it to the WHERE clause, so a
  hidden row answers 404 everywhere including a stale `If-Match` (never 412). Superusers bypass. The blog example's
  `notes` model demos owner-only rows on both the admin API and REST, sharing one policy between the two.

### Added — bounded admin export (2026-12-13)

* Added `GET /admin/api/models/{slug}/export`: bounded CSV/JSON export of a model list. The response streams lazily
  (one record per body chunk); the row set is capped at `MAX_EXPORT_ROWS` (10 000) in the adapter and
  `X-Caravel-Truncated: 0|1` always says whether the query matched more. CSV follows RFC 4180 (CRLF separators, minimal
  quoting, header row); JSON is a plain array. Filters, sort and search use the same allowlists as listing; paging does
  not apply. The endpoint goes through the same View permission guard as listing (404 for invisible models), and the admin
  UI gains an Export button. Covered on SQLite and PostgreSQL, including hostile CSV values and the truncation cap.

### Added — M3 richer models (in progress, 2026-12-11)

* Extended `AdminModel` metadata, validation, typed SeaORM binding, schema checks, OpenAPI and admin form controls for
  dates, times, UTC date-times, precision-bounded decimals, explicit enum choices, UUID primary keys and JSON. UUID primary keys
  are generated by the framework and admin detail routes now parse identifiers through the model instead of assuming `i64`.
* Added compile-pass/fail coverage and a real CRUD/schema fixture for the extended field types on SQLite and PostgreSQL;
  decimal values are normalized consistently before persistence and comparison.
* Added `caravel makemigrations --name <suffix>` (ADR-0019). It compares explicitly registered models with the current
  SQLite or PostgreSQL schema and writes a reviewable SeaORM migration file without registering or applying it. Missing
  tables and plain nullable columns can be emitted directly; destructive or application-dependent changes require
  `--allow-destructive` and still produce a non-runnable guard until the developer replaces the placeholder.
* Admin and REST retrieve endpoints now support `If-None-Match` and return an empty `304` with the current `ETag`.
* REST resources can opt into bounded limit/offset or opaque primary-key cursor pagination, with count and followable next/previous links plus matching OpenAPI metadata.
* Added inclusive range and regex model rules, typed custom field validators, model-level clean hooks, and transaction-aware
  single/composite uniqueness checks. Generated admin and REST model writes share the same validation pipeline and return
  structured field-level errors before normal constraint violations reach the database.
* REST resources can explicitly allow `?include=relation` and populate nested response DTOs through one async batch
  serializer call per page. Expanded reads are documented in OpenAPI, reject unknown/duplicate/oversized names, preserve
  related-resource scoping, and use weak representation ETags; writes remain explicit scalar foreign-key DTO fields.
* Admin model lists now support repeated exact values, typed inclusive range bounds, opt-in SQLite FTS5 / PostgreSQL
  `tsvector` phrase search, and a persisted per-model column chooser. Query fields and operators remain allowlisted, values
  are bound parameters, and full-text schema objects remain explicit application migrations.
* Added bounded atomic bulk update/delete to the admin and REST ViewSets. Requests carry 1–100 unique IDs with a strong
  ETag per row; model grants, REST scope/object permissions, hooks, Patch DTO allowlists, validation and per-row audit
  entries all run inside one transaction. The admin UI adds page selection plus explicit update/delete confirmation.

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
