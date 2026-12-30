# Requirements

## To run a built binary

* Linux (tested locally on aarch64; CI on x86_64) and macOS (CI: the SQLite and Redis suite on macOS 15). Windows (CI, since 2026-12-30):
  the SQLite suite, and the release binary migrates, serves the admin and accepts a login. Not tested on Windows: PostgreSQL, Redis, the
  background worker, building a project made with `caravel new`. `runserver --reload` does not exist there.
* Nothing else. SQLite is linked in; the admin UI (and Swagger UI) is embedded. **No Node.js, no Python.**
* *Optional:* a **PostgreSQL** server (tested on 16, 17 and 18), and a **Redis** server (for shared login limits and `worker`). See [production setup](production.md).
* Write access to the directory holding the SQLite file (WAL creates `-wal` and `-shm` files next to it).
* For anything but local use: a TLS-terminating reverse proxy (see [deployment.md](deployment.md)).

## To build

| Tool | Version | Why |
|---|---|---|
| Rust (rustup, stable) | MSRV 1.98; CI checks the SQLite suite on 1.98 and both databases on stable | everything |
| Node.js + npm | ≥ 22 (`.nvmrc` says 26) | compiling the admin UI; **build time only** |
| C compiler | gcc or clang | `sqlx-sqlite` builds the bundled SQLite |

Build order matters: the UI first (`npm ci && npm run build` in `crates/caravel-admin/frontend`), then
`cargo build --release`. A release build **fails** if `frontend/dist/index.html` is missing, on purpose.

## To develop and run the test suites

Everything above, plus:

* `sqlite3` CLI — benchmark seeding only
* *Optional:* Docker (or local servers) for PostgreSQL 17 and Redis 7 to run the full test matrix:
  `docker run -d -p 127.0.0.1:15432:5432 -e POSTGRES_USER=caravel -e POSTGRES_PASSWORD=caravel postgres:17-alpine` and
  `docker run -d -p 127.0.0.1:16379:6379 redis:7-alpine`, then set `CARAVEL_TEST_DATABASE_URL` and `CARAVEL_TEST_REDIS_URL`
  (the `rediss://` tests additionally want `CARAVEL_TEST_REDIS_TLS_URL` + `SSL_CERT_FILE`; see docs/development.md)
* `curl` — `scripts/smoke.sh`
* Playwright's Chromium — `npx playwright install chromium` inside `e2e/`
* Disk: a clean debug + release build of the workspace is several GB in `target/`.

## To run the benchmarks

* `oha` (`cargo install oha --locked`), `taskset` (util-linux), Python 3 with `venv` (Django target), ≥ 6 CPU cores
  to pin server and load generator on disjoint sets.

## Operational requirements

* **Administrator bootstrap:** `createsuperuser` must be run once; there are no default credentials.
* **Backups:** the SQLite file plus its `-wal` file, or use `sqlite3 db ".backup"` while the server runs.
* **Secrets:** none to manage. Session tokens are random per login and stored hashed; there is no signing key.
* **Clock:** session expiry uses the server's wall clock.
* **Time zone:** audit timestamps are Unix seconds (UTC); the UI shows them in the browser's local time.
