# Command-line reference

Two binaries exist (ADR-0008):

* **The project binary** (e.g. `blog`, or whatever `caravel new` generated). Its `main` is
  `caravel_cli::run::<MyProject>()`, which gives it every command below except `new`. Only the project binary can
  run them, because only it links the project's models and migrations.
* **`caravel`**, the global tool. Implements `new`; forwards every other command to `cargo run --quiet -- <command>`
  in the current directory (so it must be run inside a project).

## Global option

| Option | Default | Notes |
|---|---|---|
| `--database-url <URL>` / `DATABASE_URL` | `sqlite://db.sqlite3?mode=rwc` | SQLite (`mode=rwc` creates the file; `sqlite::memory:` loses data on exit) or PostgreSQL (`postgres://user:pass@host:5432/db`, database must exist). |

Logging: `RUST_LOG` (tracing `EnvFilter` syntax), default `info,sqlx=warn`.

## Commands

### `caravel new <NAME> [--framework-path <DIR>]`
Creates `./<NAME>` with a working project: one `Note` model, its migration, admin registration and `main.rs`.
`NAME` must be `[a-z][a-z0-9_-]*`. Dependencies are **path dependencies** on the Caravel checkout (nothing is on
crates.io yet); `--framework-path` points at the directory containing `crates/` and defaults to the checkout the tool
was built from. Refuses to overwrite a non-empty directory.

### `migrate [--status]`
Applies all pending migrations in order (admin tables first, then the project's). Idempotent. `--status` lists each
migration as `[applied]` or `[pending]` without changing anything. There is no `down` command and no automatic schema
diffing (ADR-0005).

### `runserver [--addr <IP:PORT>] [--behind-tls-proxy] [--trusted-origin <ORIGIN>]...`
Starts the server. Refuses to start while migrations are pending.

| Flag | Default | Effect |
|---|---|---|
| `--addr` | `127.0.0.1:8000` | Non-loopback addresses are **refused** unless `--behind-tls-proxy` is given |
| `--behind-tls-proxy` | off | Asserts a TLS-terminating proxy fronts the process; allows non-loopback bind and sets `Secure` on the session cookie |
| `--trusted-origin` | none | Extra `Origin` values accepted for state-changing requests (repeatable); use when the proxy rewrites `Host` |
| `--redis-url` / `REDIS_URL` | none | Share the login rate limits between instances via Redis; a malformed URL stops startup |

Stops cleanly on Ctrl-C / SIGTERM.

### `worker --redis-url <URL> [--audit-retention-days <N>] [--queue-namespace <NAME>]`
Runs background workers, like `celery worker`: the built-in maintenance jobs (purge dead sessions hourly; prune the audit log
daily, only when `--audit-retention-days` is given) plus any workers the project adds in `Project::run_workers`. Needs Redis;
refuses to start while migrations are pending or the URL is malformed. Stops cleanly (exit 0) on SIGTERM / Ctrl-C. See the
[production guide](/caravel/guides/production/).

### `createsuperuser --username <NAME>`
Creates a fully privileged administrator. Password: prompted twice (hidden) on a terminal; otherwise read from the
first line of stdin (`printf 'pw\n' | blog createsuperuser --username admin`). Rules: username 1–150 chars of
`A-Za-z0-9_.@+-`; password ≥ 12 characters, ≤ 1024 bytes, not equal to the username. Fails if the username exists.

### `createuser --username <NAME>`
Same as above but the account starts with **no** permissions.

### `grant --username <NAME> --model <SLUG> --actions <LIST>`
`LIST` is `all` or a comma-separated subset of `view,add,change,delete`. `SLUG` must be a model registered in the
project's admin (typos are rejected). Idempotent; prints how many actions were newly added. Audited as actor `cli`.

### `revoke --username <NAME> --model <SLUG> --actions <LIST>`
Removes grants; prints how many were removed. Audited.

### `permissions --username <NAME>`
Prints `superuser`, `no permissions`, or one `slug: action` line per grant.

## Exit codes

`0` success; `1` runtime failure (message on stderr, prefixed `error:`); `2` usage error (clap).

## Examples

```bash
export DATABASE_URL="sqlite:///var/lib/myapp/db.sqlite3?mode=rwc"
myapp migrate
myapp createsuperuser --username alice
myapp createuser --username bob
myapp grant --username bob --model posts --actions view,change
myapp permissions --username bob
myapp runserver --addr 0.0.0.0:8000 --behind-tls-proxy --trusted-origin https://admin.example.com
```
