# Known issues, risks and open questions

## Architectural risks / unresolved decisions

* **Metadata ↔ migration drift** is *detectable* (`check_schema`, run by the blog's tests) but not prevented, and the check
  is opt-in per model.
* **Redis is plaintext.** The `redis` crate is built without TLS features, so `rediss://` URLs do not work; use a private
  network and a password (ADR-0012).
* **Job delivery is at-least-once** and there is no job dashboard or cron-style scheduler for your own jobs (ADR-0013).
* **PostgreSQL 17 is the only tested server version**; sequence gaps and non-ASCII case-insensitive search differ from SQLite
  (ADR-0011).
* **OpenAPI.** The admin's document (3.0.3, `/admin/api/openapi.json`) describes the admin API only; the REST framework publishes its own 3.1
  document (`/openapi.json`, ADR-0015). Swagger UI cannot set the HttpOnly session cookie, so you must sign in at `/admin/` first
  (and paste the CSRF token for writes). The docs pages need a looser CSP (inline styles), confined to their subtrees.
  The REST document is validated by `oas3` plus structural checks, **not** by the official JSON Schema or Spectral; no client has been generated from it.
* **Single-declaration entity generation** (one macro producing the whole SeaORM entity) was **not prototyped**
  (ADR-0003). Open whether it is worth it.
* **Admin owns the auth tables.** REST reaches them through the `Authenticator`/`AuditSink` traits (ADR-0015), so it never depends on
  the admin crate, but accounts are still admin accounts. If non-admin users arrive, auth should probably move to its own crate (a ninth
  crate needs approval).
* **ID model.** Only one auto-increment integer primary key; the API routes parse ids as `i64`.
* **Feature coverage of fields:** no dates/decimals/enums/custom validators. Model relations and foreign-key selectors
  support integer IDs; nested relation writes and automatic related-object serialization are not implemented.
* **Distribution.** Not published; generated projects use path dependencies. `frontend/dist` is not committed, so a
  crates.io package would need it included. MSRV unknown. The bare crate name `caravel` is taken on crates.io; the
  six `caravel-*` names were free on 2026-12-06.
* **sea-orm / TanStack Table 9 are new major versions** with churn risk; ADR-0002 lists observed API differences.

## Behavioural limitations

* `PUT` requires every required field. Concurrency is optimistic (ETag/If-Match, ADR-0009); the ETag only covers the model's declared fields.
* List `total` uses `COUNT(*)` on each request; fine for small tables, unmeasured for large ones.
* Search is substring `LIKE`, no ranking/full-text. Filters are equality only.
* The UI sends `PUT` with all editable fields on edit; there is no dirty-form warning on close, and no automatic merge after a conflict (the user reloads the latest version and re-applies their change).
* Permissions and users are managed only through the CLI; the UI has no user/permission screens.
* Hash routing only (`#/posts`); deep links to individual records don't exist.
* **SQLite pool size.** SeaORM opens **one** connection to a SQLite file unless told otherwise, so every query in the process is
  serialized. This is what made the Rust targets slower than Django in the first harness runs (explained 2026-12-08: with 4 connections the
  same servers are ~3.4× faster; `bench/README.md`). The default is unchanged (`caravel_orm::connect`); set `--db-max-connections N` /
  `CARAVEL_DB_MAX_CONNECTIONS` (or use `connect_with_pool`) for concurrent loads. Changing the default is a decision for the maintainers
  (SQLite writers still serialize, and the effect on write-heavy workloads is untested).

## Repository housekeeping

* Two `ignore`d doctest snippets (illustrative code in `AdminSite` and `migrations()` docs).
* `/tmp` temp directories from earlier E2E runs (before the cleanup fix) may linger on the dev machine.

## REST framework (`caravel-rest`, ADR-0015)

* **Authentication is the admin's session cookie only.** No bearer tokens, API keys or OAuth; no CORS. Browser use needs the cookie path
  widened (`AdminConfig::session_cookie_path`), which sends the cookie to every route of the application.
* **No rate limiting on REST endpoints** (the admin login keeps its limiter). `RestError::RateLimited` exists for handlers that add one.
* **A stale/invalid session cookie is a 401 even on a public endpoint** (as in DRF); only the *absence* of credentials means anonymous.
* **DTOs, mappings and policies are hand-written** (no derive; ADR-0016), and validation is hand-written (no Garde/Validator). Function-based
  views must check access themselves; nothing but authentication and CSRF is enforced for them, and their `#[utoipa::path]` text is only as
  truthful as its author (the framework checks conflicts and duplicate operation ids, not schema accuracy).
* **Only page-number pagination.** Deep pages cost an `OFFSET` scan, `count` is a `COUNT(*)` per list request, and `search`/`contains` use
  `LOWER(col) LIKE '%…%'`, which cannot use an index: measure before exposing large tables. Page size and filter-value lengths are capped, but there is
  no query cost limit.
* **Audit entries are written after the change commits** (best-effort), like the admin's. A no-op update (empty PATCH) writes and audits nothing.
* **Fail-closed DTOs:** a request/patch/update DTO whose schema is not a plain object (`#[serde(flatten)]`, enums) cannot be used with a ViewSet or `Body`
  (500 at request time, logged); use a plain struct.
* **Only the admin's id model has been exercised:** one auto-increment integer primary key (`Pk = i32`/`i64`); string or composite keys are untested.
* **PostgreSQL prepared-statement hazard (fixed, but worth knowing):** sqlx caches statements per connection by SQL text; binding the same
  query with different integer widths (`int4` vs `int8`) fails on PostgreSQL. Admin and REST both bind ids as `i64`; SeaORM's no-op
  `update()` re-select binds `i32`, which is why empty PATCHes no longer call it. Any new code path that binds ids must use the same width.
* **Not benchmarked:** authenticated requests, writes, PostgreSQL (see `bench/README.md` for the one measured endpoint).
