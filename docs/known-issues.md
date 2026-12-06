# Known issues, risks and open questions

## Architectural risks / unresolved decisions

* **Metadata ↔ migration drift** is *detectable* (`check_schema`, run by the blog's tests) but not prevented, and the check
  is opt-in per model.
* **Redis is plaintext.** The `redis` crate is built without TLS features, so `rediss://` URLs do not work; use a private
  network and a password (ADR-0012).
* **Job delivery is at-least-once** and there is no job dashboard or cron-style scheduler for your own jobs (ADR-0013).
* **PostgreSQL 17 is the only tested server version**; sequence gaps and non-ASCII case-insensitive search differ from SQLite
  (ADR-0011).
* **OpenAPI** describes the admin API only (not routes you add), and Swagger UI cannot set the HttpOnly session cookie, so you
  must sign in at `/admin/` first (ADR-0014). The docs page needs a looser CSP (inline styles), confined to its subtree.
* **Single-declaration entity generation** (one macro producing the whole SeaORM entity) was **not prototyped**
  (ADR-0003). Open whether it is worth it.
* **Admin owns the auth tables.** If non-admin users arrive, auth should probably move to its own crate (a seventh
  crate needs approval).
* **ID model.** Only one auto-increment integer primary key; the API routes parse ids as `i64`.
* **Feature coverage of fields:** no dates/decimals/enums/relations/uniqueness/custom validators.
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
* Rust SQLite access goes through SeaORM/sqlx; the 3-second harness *validation run* (not a measurement, discarded)
  showed both Rust targets below the Django target on the same data. That is **unexplained** (suspects: sqlx's
  per-connection worker threads and pre-acquire pings, pool sizing). It must be profiled before any performance
  statement is made either way. Nothing in this repository claims a performance result.

## Repository housekeeping

* Vite scaffold leftovers are unused and could not be removed by the automated session (a safety check blocked the
  `rm`): `crates/caravel-admin/frontend/README.md`, `frontend/public/icons.svg`, `frontend/src/assets/`.
* Two `ignore`d doctest snippets (illustrative code in `AdminSite` and `migrations()` docs).
* The GitHub Actions workflow was never run in GitHub; each step was run locally instead.
* `/tmp` temp directories from earlier E2E runs (before the cleanup fix) may linger on the dev machine.
