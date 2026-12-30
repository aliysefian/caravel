# Known issues, risks and open questions

## Architectural risks / unresolved decisions

* **Metadata ↔ migration drift** is detectable with `check_schema` and `makemigrations`, but neither applies changes.
  `makemigrations` inspects only explicitly registered models, does not infer renames/defaults/backfills, and emits a
  non-runnable review placeholder for destructive or application-dependent changes. Cyclic foreign keys between two
  entirely new tables still require a hand-written migration (ADR-0019).
* **Redis TLS verifies against the system trust store.** The `redis` crate is built with its rustls backend (pure Rust, no
  OpenSSL system dependency); `rediss://` server certificates are verified against the trust store, which honours
  `SSL_CERT_FILE`/`SSL_CERT_DIR`. An untrusted certificate fails verification and the login limiter degrades to the
  per-process fallback — indistinguishable from an unreachable Redis except in the warning log. The `#insecure` escape
  hatch is deliberately not compiled in (`tls-rustls-insecure` stays off), so verification cannot be waived by URL
  (ADR-0012).
* **Job delivery is at-least-once**; declared cron schedules give one enqueue per tick across instances (Redis lock),
  but missed ticks are not replayed. The jobs dashboard reads apalis-redis 1.x's key layout and lists only queues with a
  registered worker; cancelling is API-only (no UI control yet) (ADR-0013; ADR-0023).
* **PostgreSQL 16, 17 and 18 are tested; older versions are not.** The browser and smoke tests use 17. Sequence gaps and non-ASCII case-insensitive search differ from SQLite
  (ADR-0011).
* **OpenAPI.** The admin's document (3.0.3, `/admin/api/openapi.json`) describes the admin API only; the REST framework publishes its own 3.1
  document (`/openapi.json`, ADR-0015). Swagger UI cannot set the HttpOnly session cookie, so you must sign in at `/admin/` first
  (and paste the CSRF token for writes). The docs pages need a looser CSP (inline styles), confined to their subtrees.
  The REST document is validated by `oas3` plus structural checks and by the pinned official OpenAPI 3.1
  JSON Schema in CI, and a TypeScript client generated from it is exercised there against the release binary; Spectral is
  not used. In Swagger UI a bearer token works only in a browser without an admin session: the browser adds the session
  cookie by itself, and a request carrying both credentials is a 400 (ADR-0021).
* **Single-declaration entity generation** (one macro producing the whole SeaORM entity) was **not prototyped**
  (ADR-0003). Open whether it is worth it.
* **Identity lives in `caravel-auth`.** Accounts, sessions, grants and groups are owned by the ninth crate
  ([ADR-0021](adr/0021-auth-crate.md)); `caravel-admin` consumes it and re-exports the modules, and migration names
  moved unchanged. REST still reaches identity only through the `Authenticator`/`AuditSink` traits (ADR-0015), so it
  depends on neither `admin` nor `auth`. Bearer tokens joined the auth crate in M4-04 and password-reset tokens in
  M4-07, two-factor login in M4-06.
* **ID model.** Admin models support one auto-increment integer or framework-generated UUID primary key. Composite and
  application-assigned primary keys are not supported. UUID audit events retain the record in `detail`, but the legacy
  integer `record_id` column is null.
* **Feature coverage of fields:** dates, times, UTC date-times, precision-bounded decimals, explicit enums, UUIDs and JSON are
  implemented and pass SQLite and PostgreSQL fixtures. Declarative ranges/regex, custom field validators, model clean hooks and
  database-backed uniqueness checks run for generated admin and REST model writes. REST DTO validation and OpenAPI schemas remain
  application-owned, function-based views must invoke their own validation, and a concurrent uniqueness race may fall through to
  the database constraint's generic response. Nested relation writes are depth-1 and create-only by design: a parent
  may declare child slugs with `#[admin(nested = "…")]` and a create body may carry up to 100 child objects, created
  in one transaction with the parent link injected server-side; updates reject the nested key, and there is no nested
  replace, cascade or delete. Related-object reads are explicit:
  each resource allowlists `include=` fields and implements its own batched, permission-aware query.
* **Distribution.** Not published; generated projects use path dependencies. `frontend/dist` is not committed, so a
  crates.io package would need it included. Rust 1.98 is the declared MSRV. The bare crate name `caravel` is taken on crates.io; the
  six `caravel-*` names were free on 2026-12-06. [ADR-0022](adr/0022-release-and-publication.md) proposes the process.
* **sea-orm / TanStack Table 9 are new major versions** with churn risk; ADR-0002 lists observed API differences.

## Behavioural limitations

* **CSRF tokens are stored in plaintext at rest while session tokens are hashed — deliberate** (M6-02 audit; rationale in
  [docs/security.md](security.md) item 5). A CSRF token is not a bearer credential: it authenticates nothing without the
  HttpOnly session cookie, which the database never holds, so hashing it at rest adds no protection against database read
  access while breaking the `current_session` bootstrap the UI uses for new tabs.
* `PUT` requires every required field. Concurrency is optimistic (ETag/If-Match, ADR-0009). Expanded REST retrieves use a
  weak representation ETag that also covers serialized related data; fetch the unexpanded object for the strong `If-Match` value.
* **List `total` is a cached `COUNT(*)` with bounded staleness (M6-06).** No strategy makes an exact count O(1), so admin and
  REST list totals are memoized in a process-local TTL cache (`caravel_core::CountCache`; 1 s default, 256 query shapes) keyed by
  model, caller row-policy identity, search term and filters — paging and ordering are excluded from the key. Framework writes
  invalidate the model's entries after commit, so totals stay exact under sequential use; concurrent writes, writes from other
  processes and direct SQL can leave a stale `total` for up to the TTL (per node in a multi-process deployment). Transactional
  `*_in` writes invalidate *before* the caller's transaction commits: a rollback costs a spurious re-measure, never a wrong
  total. The records themselves and REST's `exists()` are always exact.
* Backend full-text search is opt-in per model and requires explicit migration objects (FTS5 table/triggers on SQLite,
  matching GIN expression index on PostgreSQL). It is phrase matching; admin **list** results are relevance-ranked (SQLite:
  bm25 via a JOIN on the FTS table, PostgreSQL: `ts_rank`), unless the client asks for an explicit `sort`, which wins.
  Exports keep the deterministic query order — ranking is a list concern. Models without the option retain case-insensitive
  substring search. Admin filters support repeated exact values and inclusive ranges, but not arbitrary contains/regex operators.
* After a conflict the edit form compares both versions and merges per whole field: two changes inside one text field need a choice
  or a manual edit. A date-time that was edited in the form is saved without seconds.
* Bulk update/delete is intentionally bounded to 100 targets and all-or-nothing, also with *Select all matching*: more matches are
  refused, not truncated. One match the caller may read but not write (a row policy) makes the whole operation a 404. The UI
  updates one field per operation.
* Audit filters compare exact values, have no index of their own (a large log is scanned) and are not kept in the page address.
* **Export is capped and streams, but holds a pool slot for the body's life.** `GET /models/{slug}/export` streams the row set
  from the database (sea-orm's `stream` feature; one record per body chunk, pulled as the connection drains) up to
  `MAX_EXPORT_ROWS` (10 000); neither the row set nor the file is buffered whole. Truncation is signalled with
  `X-Caravel-Truncated` (decided before the first record via the cached count, so a stale total can make it off by the bounded
  staleness window at the cap). A database failure *during* the body cannot change the 200 status: it is logged and the body
  ends. Exports are read operations and write no audit entries (like list). The stream holds one pooled connection until the
  body finishes or is abandoned: at the default single-connection SQLite pool this can lower export throughput under load
  (measured 29 → 23 req/s at 64 connections) while cutting peak RSS 86 → 27 MB; with `CARAVEL_DB_MAX_CONNECTIONS=8` streaming
  is faster again (40 vs 36 req/s) and uses far less memory (43 vs 205 MB). Raise the pool for export-heavy deployments.
* Account grants are per model and action; the superuser-only UI handles creation, deactivation and grants, while CLI management remains available. Groups (ADR-0020) are managed by the CLI and by the superuser-only admin API/UI; the user screens show direct grants only, not the grants a user receives through groups (the CLI's `permissions --username` shows provenance). Row-level rules are application-supplied (`RowPolicy`). On create, the policy's `on_create` hook sees the caller and the validated editable values and may override them or reject the request; it cannot set primary-key or read-only fields, and on REST it runs only when the resource returns the policy from `ModelResource::row_policy` (scoping stays in `scope`).
* **`is_staff` is a creation-time decision (ADR-0021).** A non-staff account (the `createuser` default) gets 403 on every `/admin/` route even with a valid session; accounts created through the admin UI or with `createuser --staff` are staff. There is no UI screen or CLI command to flip the flag afterwards — promoting an account means touching the database directly (`UPDATE admin_users SET is_staff = TRUE`), which is deliberately out of band until the identity work of M4 settles. The REST API is unaffected by the flag: `IsAdmin` still means superuser, and `ModelPermissions` still means grants.
* **Two-factor login (M4-06) is optional and has gaps.** The secrets are stored in plaintext, because the server needs them and the
  framework manages no keys. It cannot be made mandatory. Only staff can turn it on, since the screens are in the admin. New
  recovery codes need turning it off and on again. Bearer tokens need no code. Someone who knows the password can use up the
  account's attempts and so block its codes until the window ends. No passkeys.
* **Uploaded files (ADR-0028).** Files are held in memory whole while they are read or written (at most 32 MiB each), without
  range requests. Images are not resized and keep their metadata, including a photo's location. Files published with
  `media::public_router` are readable by anyone who has the address, and caches keep them for a day after deletion. Files of
  rows removed by `ON DELETE CASCADE`, by SQL or by a crash in the middle of an upload stay in the storage; nothing collects them.
* **`caravel runserver --reload` (M5-12)** is not available on Windows. It rebuilds for every change, templates included, and does not
  watch path dependencies outside the project. A server that writes into its own project folder is restarted each time,
  except for `media/`, databases and logs.
* **Static files (M5-04)** are sent uncompressed. An address with an old hash is a 404, so in a rolling deployment a page of one
  version can miss its stylesheet when the other version answers.
* **Password recovery (M4-07) has no UI surface yet.** Reset tokens are issued over the admin API (superusers) and the CLI (`resetpassword`); the exchange endpoint (`POST /admin/api/reset-password`) is public by design. The token is not emailed (accounts have no email address, M5-13): it travels out of band. A token issued while an account is active stays redeemable after deactivation (the account still cannot sign in).
* **Email (`caravel_core::mail`, M5-05).** SMTP is tested against an in-process server only. No attachments, custom headers, DKIM or
  connection reuse; addresses are ASCII only. A `Timeout` leaves the outcome unknown, so a retry can deliver twice. An application
  that enables `lettre`'s own `tracing` feature logs the SMTP login at debug level.
* **Application cache (M5-06): the lifetime is the only guarantee against stale data.** A `delete` that fails (Redis unreachable)
  leaves the entry in place until it expires. Single flight, and "a delete keeps an outdated computation out", hold within one
  process. `MemoryCache` is per process. `CacheKey::for_caller` identifies the caller but not their grants: check permissions before
  reading. `RedisCache::clear` scans the whole Redis database; Redis Cluster is not supported.
* Admin record deep links use hash routing (`#/posts/42`); server routes remain under `/admin/`.
* **SQLite pool size.** SeaORM opens **one** connection to a SQLite file unless told otherwise, so every query in the process is
  serialized. This is what made the Rust targets slower than Django in the first harness runs (explained 2026-12-08: with 4 connections the
  same servers are ~3.4× faster; `bench/README.md`). The default is unchanged (`caravel_orm::connect`); set `--db-max-connections N` /
  `CARAVEL_DB_MAX_CONNECTIONS` (or use `connect_with_pool`) for concurrent loads. Future changes require write-load evidence
  (SQLite writers still serialize, and the effect on write-heavy workloads is untested). ADR-0017 keeps this default
  deliberately; the chosen-default benchmark was rerun on 2026-12-11 (see `bench/README.md`).

## Repository housekeeping

* **CI did not run on GitHub from 2026-12-09 to 2026-12-13.** `.github/workflows/ci.yml` contained an unquoted `: ` in a step
  name; GitHub reports such a file as a zero-job *failure* run named after the file path. The commits in that window were
  verified locally only; CI has been green since the fix. `python3 scripts/check-workflows.py` parses the workflows strictly
  and must run before pushing a workflow change.
* `/tmp` temp directories from earlier E2E runs (before the cleanup fix) may linger on the dev machine.

* `cargo audit` warns that `chrono` is unmaintained (RUSTSEC-2026-0543, 2026-09-14; no vulnerability). SeaORM and Caravel's date
  fields depend on it.

## REST framework (`caravel-rest`, ADR-0015)

* **Authentication: the admin's session cookie, or a bearer / API token** (M4-04, ADR-0021). OAuth is not implemented; CORS is
  opt-in with explicit origins but the session cookie is `SameSite=Strict`, so CORS alone cannot enable cross-site session
  authentication. Browser use needs the cookie path widened (`AdminConfig::session_cookie_path`), which sends the cookie to
  every route of the application.
* **No REST rate limits by default** (the admin login keeps its limiter). Applications can set a per-operation
  `RouteLimit` with the process-local or Redis-backed `RateLimit`; peer-IP limits behind a proxy are shared across its clients.
* **A stale/invalid session cookie is a 401 even on a public endpoint** (as in DRF); only the *absence* of credentials means anonymous.
* **DTOs, mappings and policies are hand-written** (no derive; ADR-0016), and validation is hand-written (no Garde/Validator). Function-based
  views must check access themselves; nothing but authentication and CSRF is enforced for them, and their `#[utoipa::path]` text is only as
  truthful as its author (the framework checks conflicts and duplicate operation ids, not schema accuracy).
* **Query cost.** Page-number and limit/offset pagination can require an `OFFSET` scan (cursor pagination avoids deep
  offsets); list `total` is a cached `COUNT(*)` (bounded staleness — see above), so repeated identical query shapes skip the
  O(N) count scan; `search`/`contains` use `LOWER(col) LIKE '%…%'`, which cannot use an index (models with a full-text index
  rank through their index instead). Sizes and filter values are capped, but there is no general query cost limit.
* **Audit:** admin and REST model CRUD plus account writes commit their audit row in the same database transaction. Login/logout,
  CLI grants and custom actions performing SQL directly remain best-effort. A no-op update (empty PATCH) writes and audits nothing.
* **Fail-closed DTOs:** a request/patch/update DTO whose schema is not a plain object (`#[serde(flatten)]`, enums) cannot be used with a ViewSet or `Body`
  (500 at request time, logged); use a plain struct.
* **REST primary keys:** typed `Pk` values include integer and UUID-compatible SeaORM values; composite keys are unsupported.
* **PostgreSQL prepared-statement hazard (fixed, but worth knowing):** sqlx caches statements per connection by SQL text; binding the same
  query with different integer widths (`int4` vs `int8`) fails on PostgreSQL. Admin and REST both bind ids as `i64`; SeaORM's no-op
  `update()` re-select binds `i32`, which is why empty PATCHes no longer call it. Any new code path that binds ids must use the same width.
* **Benchmark scope:** authenticated list/retrieve/create have short Caravel-only SQLite samples;
  the admin has lists and creates on SQLite and PostgreSQL next to a Django admin. Sustained workloads have not been measured.
  In a normal build creates on SQLite are slower than Django's (`fsync` instead of `fdatasync`; [deployment.md](deployment.md) has the build flag).

## HTML pages and forms (`caravel-web`)

* **Arriving from another site while signed in.** The session cookie is `SameSite=Strict`, so the first page after an external link
  is shown as anonymous, and a form sent from it is refused (403) because the cookie is sent then. Moving within the site
  solves it; reloading does not (task M5-14).
* **Non-staff accounts cannot sign out:** `/admin/api/logout` answers them 403. It matters more now that they can use public pages
  (task M5-14). Their session ends when it expires.
* The CSRF token is constant for a session. A proxy that compresses pages with forms could leak it (BREACH): do not compress them.
* Behind a reverse proxy all visitors share one comment budget in the blog, because the limit uses the peer's address.
* The blog's page writes comments directly, so a cached comment total in the admin can lag until it expires.
* Without Redis, REST and pages count failed bearer attempts separately.
* The 408 (timeout) response carries the security headers by layer order; this is not tested.

## Test data (`caravel_orm::testing`)

* Fixtures and factories write directly to the database: no audit entry is recorded, row policies do not run, and a running
  application may show a cached list total until it expires.
* A fixture that violates an `INITIALLY DEFERRED` constraint is refused at commit, without naming the entry.
* PostgreSQL sequences are adjusted only when the id column owns its sequence (`SERIAL` or identity).

## Application settings (`caravel_core::settings`)

* Sections using `#[serde(flatten)]`, `#[serde(tag)]` or `#[serde(untagged)]` are refused at startup, because unknown keys
  would go unnoticed. The check relies on serde's derived wording; a custom `#[serde(expecting)]` bypasses it.
* Lists of sections, and list items containing commas, can only be written in the file.
* The message of a type's own `TryFrom`/`FromStr` is not shown, because it may quote a secret.
* `Secret` does not wipe memory. Settings are read once; changing them needs a restart.
* Only `runserver` and `worker` check the application's settings.
* On Kubernetes, a Service named like the prefix injects variables that count as unknown settings
  (`enableServiceLinks: false`).
