# Command-line reference

Two binaries exist (ADR-0008). The commands named in the task brief map as follows: `caravel new`, `caravel startapp`, `caravel makemigrations`, `caravel migrate`,
`caravel runserver`, `caravel openapi export` (the tool is `caravel`, not `djangors`).


* **The project binary** (e.g. `blog`, or whatever `caravel new` generated). Its `main` is
  `caravel_cli::run::<MyProject>()`, which gives it every command below except `new`. Only the project binary can
  run them, because only it links the project's models and migrations.
* **`caravel`**, the global tool. Implements `new`; forwards every other command to `cargo run --quiet -- <command>`
  in the current directory (so it must be run inside a project). It also has [`runserver --reload`](#--reload).

## Global option

| Option | Default | Notes |
|---|---|---|
| `--database-url <URL>` / `DATABASE_URL` | `sqlite://db.sqlite3?mode=rwc` | SQLite (`mode=rwc` creates the file; `sqlite::memory:` loses data on exit) or PostgreSQL (`postgres://user:pass@host:5432/db`, database must exist). On Windows write an absolute path with forward slashes: `sqlite://C:/data/db.sqlite3?mode=rwc`. |
| `--db-max-connections <N>` / `CARAVEL_DB_MAX_CONNECTIONS` | SeaORM's default: **1** for SQLite files, 10 for PostgreSQL | Pool size (1–200). A SQLite file with a single connection serializes all queries; raise it for concurrent load (see `bench/README.md`). In-memory SQLite always uses 1. |

Logging: `RUST_LOG` (tracing `EnvFilter` syntax), default `info,sqlx=warn`.

## Commands

### `caravel new <NAME> [--framework-path <DIR>]`
Creates `./<NAME>` with a working project: one `Note` model with its migration and admin registration, a REST API ready for
`startapp`, a public page at `/` (`src/pages.rs`, `templates/`, `static/`; [web.md](web.md)), typed settings (`src/settings.rs`;
[settings.md](settings.md)) and a test (`tests/pages.rs`, run it with `cargo test`). There are no accounts until you create one.
The settings are read from `<NAME>.toml`, if it exists, and from variables such as `MY_SITE_TITLE` for `my-site`; names that start
with `caravel`, `cargo`, `rust`, `rustup`, `database` or `redis` get the prefix `MY_...`, because those variables belong to others.
`NAME` must be `[a-z][a-z0-9_-]*`. Dependencies are **path dependencies** on the Caravel checkout (nothing is on
crates.io yet); `--framework-path` points at the directory containing `crates/` and defaults to the checkout the tool
was built from. Refuses to overwrite a non-empty directory.

### `caravel startapp <NAME> [--model <TypeName>]`
Run inside a project. Creates `src/<NAME>/` with the Django-style files for a REST-enabled app — `models.rs` (entity + `AdminModel`),
`migration.rs` (explicit migration with a stable, dated name), `serializers.rs` (create/update/patch/response DTOs), `permissions.rs`,
`services.rs`, `views.rs` (a `ModelResource`), `urls.rs`, `admin.rs` — and prints **four explicit edits** to make (`pub mod`, the migration
registration, the admin registration, the REST route merge); it changes nothing else and refuses to overwrite. `NAME` is `[a-z][a-z0-9_]*`
(also the URL segment and table name; reserved: `admin api docs migrator note self super crate`, and the name of any existing `src/<NAME>.rs`); `--model` defaults to the CamelCase of `NAME`.
Verified end to end by `scaffold_e2e` (generate → wire → compile → migrate → serve → create a record through the REST API and see it in the admin; then open the public page and edit it under `runserver --reload`).

### `openapi export [--output <FILE>]`
Project command. Prints (or writes) the project's REST OpenAPI 3.1 document as JSON. It does **not** open the database. Available when the
project overrides `Project::openapi()` (the blog and `caravel new` projects do); otherwise it fails with "this project does not define a REST API".

### `migrate [--status]`
Applies all pending migrations in order (admin tables first, then the project's). Idempotent. `--status` lists each
migration as `[applied]` or `[pending]` without changing anything. There is no `down` command (ADR-0005).

### `makemigrations --name <SUFFIX> [--output-dir <DIR>] [--allow-destructive]`

Compares models explicitly registered in the project's `AdminSite` with the current SQLite or PostgreSQL schema and
writes a reviewable SeaORM migration file. The default output directory is `src/migrator`. It refuses to run while
migrations are pending. It adds a safe migration to `src/migrator.rs` (or `migrator/mod.rs`) when that file has the
scaffolded shape, and otherwise prints the two lines to add. It never applies schema changes.

Missing tables and plain nullable columns produce executable reversible operations. Removals, required-column additions,
type/nullability/key changes and constraint changes are refused unless `--allow-destructive` is present. That option only
writes a guarded file: `ALLOW_DESTRUCTIVE` remains `false`, and the forward/reverse placeholder must be replaced after
review. Renames, defaults and data backfills are never guessed (ADR-0019).

### `runserver [--addr <IP:PORT>] [--behind-tls-proxy] [--trusted-origin <ORIGIN>]...`
Starts the server. Refuses to start while migrations are pending.

| Flag | Default | Effect |
|---|---|---|
| `--addr` | `127.0.0.1:8000` | Non-loopback addresses are **refused** unless `--behind-tls-proxy` is given |
| `--behind-tls-proxy` | off | Asserts a TLS-terminating proxy fronts the process; allows non-loopback bind and sets `Secure` on the session cookie |
| `--trusted-origin` | none | Extra `Origin` values accepted for state-changing requests (repeatable); use when the proxy rewrites `Host` |
| `--redis-url` / `REDIS_URL` | none | Share the login rate limits between instances via Redis (`redis://` or `rediss://`); a malformed URL stops startup. Also enables the jobs dashboard in projects that mount it |
| `--queue-namespace` | `caravel` | Queue-name prefix the jobs dashboard reads; must equal `worker --queue-namespace` |

Stops cleanly on Ctrl-C / SIGTERM.

#### `--reload`

`caravel runserver --reload [other flags]`, for development on Linux and macOS: rebuilds and restarts the server when a file of
the project changes. It belongs to the global `caravel` tool; the project binary does not know it. The other flags are
passed on unchanged, so the rules for `--addr` stay the same.

* It looks at the files in the current directory twice a second and waits until a burst of changes is over.
* The running server stays up during the build. If the build fails, you see the compiler's message, the old version goes on
  running, and the next change is tried again. If it succeeds, the old server is stopped first (SIGTERM, after 5 seconds SIGKILL)
  and the new one started when it is gone.
* If the server itself stops with an error, for example because migrations are pending, the next change starts it again.
* Ctrl-C and SIGTERM stop the server or a running build, too. Killing `caravel` with SIGKILL leaves the server running.
* Not watched: hidden files, the folder `media/` (uploads), `target/` and other Cargo output, `node_modules/`, `Cargo.lock`, `*.sqlite3`, `*.sqlite`, `*.db`,
  `*.log`, `*.tmp`, backups ending in `~`, linked folders, and everything outside the current directory (path dependencies). Any other
  file counts, so an application that writes files into its own project folder is restarted each time it does.

### `worker --redis-url <URL> [--audit-retention-days <N>] [--queue-namespace <NAME>]`
Runs background workers, like `celery worker`: the built-in maintenance jobs (purge dead sessions hourly; prune the audit log
daily, only when `--audit-retention-days` is given), the project's declared cron schedules (`Project::schedules`,
five-field expressions in UTC, ADR-0023), and any workers the project adds in `Project::run_workers`. Needs Redis;
refuses to start while migrations are pending or the URL is malformed. Stops cleanly (exit 0) on SIGTERM / Ctrl-C. See the
[production guide](/caravel/guides/production/).

### `createsuperuser --username <NAME> [--email <ADDRESS>]`
Creates a fully privileged administrator. Password: prompted twice (hidden) on a terminal; otherwise read from the
first line of stdin (`printf 'pw\n' | blog createsuperuser --username admin`). Rules: username 1–150 chars of
`A-Za-z0-9_.@+-`; password ≥ 12 characters, ≤ 1024 bytes, not equal to the username. Fails if the username exists.
`--email` is where password reset links may be mailed, if the application offers them ([web.md](web.md#forgotten-passwords)). It is not
verified, and one address belongs to one account.

### `createuser --username <NAME> [--staff] [--email <ADDRESS>]`
Same as above but the account starts with **no** permissions, and — unless `--staff` is given — with `is_staff = false`:
a non-staff account can sign in, but every `/admin/` route except logout is a **403** with its session (ADR-0021); its grants then
apply to the REST API (which is unaffected by the flag). Use `--staff` when the account should be able to reach
`/admin/` (the grants still decide what it may do there). There is no command to flip the flag afterwards; it is a
creation-time decision (see `docs/known-issues.md`).

### `grant --username <NAME> --model <SLUG> --actions <LIST>`
`LIST` is `all` or a comma-separated subset of `view,add,change,delete`. `SLUG` must be a model registered in the
project's admin (typos are rejected). Idempotent; prints how many actions were newly added. Audited as actor `cli`.

### `revoke --username <NAME> --model <SLUG> --actions <LIST>`
Removes grants; prints how many were removed. Audited.

### `permissions --username <NAME>`
Prints `superuser`, `no permissions`, or one `slug: action` line per grant. Group-derived grants are marked with their
source: `(direct)` or `(via editors)` (ADR-0020).

### `creategroup --name <NAME>`
Creates a group: a named bundle of `(model, action)` grants its members inherit. Names follow the model-slug rule
(1–100 characters of `[a-z0-9_-]`); duplicates are rejected. Audited as `group_created`.

### `deletegroup --name <NAME>`
Deletes the group, its memberships and its grants, explicitly in one transaction (no reliance on foreign-key cascades,
which SQLite does not enforce by default). Audited as `group_deleted`.

### `groupgrant --group <NAME> --model <SLUG> --actions <LIST>`
Grants actions on a model to a group; `SLUG` must be a registered model, `LIST` follows the `grant` rule. Idempotent;
audited as `group_permission_granted` when anything changed.

### `grouprevoke --group <NAME> --model <SLUG> --actions <LIST>`
Removes the grants; prints how many were removed. Audited as `group_permission_revoked`.

### `addgroup --username <NAME> --group <NAME>` / `removegroup --username <NAME> --group <NAME>`
Membership changes take effect on the member's very next request (permissions are loaded per request). Audited as
`group_joined` / `group_left`.

### `createtoken --username <NAME> [--name <LABEL>] [--ttl <SECONDS>]`
Issues a bearer / API token for `<NAME>` (M4-04, ADR-0021). The secret is printed **exactly once** and is never
stored (only its SHA-256 and an 8-character lookup prefix are). The token acts as its owner — the owner's grants are
re-read on every request — so issuance requires an active account (an inactive owner's tokens are rejected on every
request). `--name` is 1–100 characters (default `cli`); `--ttl` is 1–315360000 seconds (default 90 days = 7776000).
Audited as `token_created` with actor `cli`.

### `revoketoken --id <ID>`
Revokes a token by id; effective on the token's very next request. Idempotent: revoking an already-revoked token keeps
its original `revoked_at` and adds no second audit row. Audited as `token_revoked` only when something changed.

### `tokens [--username <NAME>]`
Lists tokens, oldest first, with their lifecycle: id, name, owner, created, expires, last used, and status
(`active` / `expired` / `revoked`). The secret is never printed. `--username` filters to one owner's tokens.

### `resetpassword --username <NAME>`
Issues a single-use password-reset token for `<NAME>` (M4-07). The token is printed **exactly once** (only its
SHA-256 is stored), expires one hour after issuance, and issuance supersedes the account's outstanding tokens. The
owner redeems it with `POST /admin/api/reset-password`, which replaces the password and destroys every session of the
account. Refuses unknown and inactive owners (the same rule the admin API applies). Audited as
`reset_token_created` with actor `cli`. The command mails nothing: hand the token over yourself. The owner can
also enter it on the application's `/accounts/reset-password` page, if there is one.

### `setemail --username <NAME> (--email <ADDRESS> | --clear)`
Sets or removes the account's email address. Reset links that were already sent stop working. Audited as `email_changed` with
actor `cli`.

### `resettotp --username <NAME>`
Removes the two-factor login of `<NAME>`, with its recovery codes, and ends every session of the account; the password
alone is then enough to sign in. For an owner who lost both the device and the recovery codes, above all the last
superuser: everybody else can ask a superuser to do it in the admin. Fails for an unknown user and for an account without
two-factor login. Audited as `totp_reset` with actor `cli`.

## Exit codes

`0` success; `1` runtime failure (message on stderr, prefixed `error:`); `2` usage error (clap).

## Examples

```bash
export DATABASE_URL="sqlite:///var/lib/myapp/db.sqlite3?mode=rwc"
myapp migrate
myapp makemigrations --name add_publish_date
myapp createsuperuser --username alice
myapp createuser --username bob
myapp createuser --username carol --staff
myapp grant --username bob --model posts --actions view,change
myapp permissions --username bob
myapp createtoken --username bob --name deploy-key --ttl 7776000
myapp tokens --username bob
myapp revoketoken --id 1
myapp resetpassword --username bob
myapp setemail --username bob --email bob@example.com
myapp resettotp --username alice
myapp runserver --addr 0.0.0.0:8000 --behind-tls-proxy --trusted-origin https://admin.example.com
```
