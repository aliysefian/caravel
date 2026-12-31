# Configuration

Caravel has deliberately few knobs. Everything below is the complete list. Settings that belong to your application (a file plus
environment variables, checked at startup) are described in [settings.md](settings.md).

## Runtime: command-line flags and environment

| Setting | Where | Default |
|---|---|---|
| Database URL | `--database-url` / `DATABASE_URL` | `sqlite://db.sqlite3?mode=rwc`; also `postgres://user:pass@host:5432/db` |
| Redis URL (shared login limits; required by `worker`) | `--redis-url` / `REDIS_URL` | none (limits stay per-process) |
| Audit retention (worker) | `--audit-retention-days` / `CARAVEL_AUDIT_RETENTION_DAYS` | none (audit log kept forever) |
| Queue namespace (worker) | `worker --queue-namespace` | `caravel` |
| Bind address | `runserver --addr` | `127.0.0.1:8000` |
| Behind TLS proxy | `runserver --behind-tls-proxy` | off (non-loopback bind refused) |
| Trusted origins | `runserver --trusted-origin` (repeatable) | none |
| Log filter | `RUST_LOG` | `info,sqlx=warn` |

## `AdminConfig` (library users)

Passed to `AdminSite::new(db, config)`; the CLI builds it from the flags above and leaves the rest at defaults.

| Field | Default | Meaning |
|---|---|---|
| `secure_cookies: bool` | `false` (`true` with `--behind-tls-proxy`) | `Secure` attribute on the session cookie. Must be true whenever users reach the admin over HTTPS. |
| `session_cookie_path: String` | `"/admin"` | `Path` of the session cookie. Widen it (e.g. `"/"`) so that a REST API outside `/admin` receives the same session; see [rest-security.md](rest-security.md). Not settable from the CLI (the project's `Project::router` sets it). |
| `trusted_origins: Vec<String>` | `[]` | Extra `Origin` values accepted for login and state-changing requests |
| `session_idle_timeout: Duration` | 2 h | Session ends after this much inactivity |
| `session_max_age: Duration` | 12 h | Session ends this long after login regardless |
| `login_attempts_per_ip: usize` | 20 | per `login_window`, keyed by peer address. The same number of two-factor codes per address |
| `login_attempts_per_user: usize` | 5 | per `login_window`, keyed by lower-cased username (first 150 chars). The same number of two-factor codes per account |
| `login_window: Duration` | 15 min | sliding window for both limits |
| `redis_url: Option<String>` | `None` | share the login limits between instances through Redis (falls back to per-process if unreachable) |
| `totp_issuer: String` | `"Caravel"` | the name authenticator apps show for this site's two-factor codes |
| `redis_prefix: String` | `"caravel"` | namespace for this app's Redis keys |
| `queue_namespace: String` | `"caravel"` | queue-name prefix the jobs dashboard reads (`runserver --queue-namespace`); must be the namespace the workers use |

## Fixed limits (constants, change requires a rebuild)

| Constant | Value | Where |
|---|---|---|
| Request body limit | 1 MiB | `caravel_http::BODY_LIMIT_BYTES` |
| Request timeout | 30 s | `caravel_http::REQUEST_TIMEOUT` |
| Page size | default 25, max 100 | `caravel_core::{DEFAULT_PER_PAGE, MAX_PER_PAGE}` |
| Password length | 12 chars … 1024 bytes | `caravel_admin::auth::{MIN_PASSWORD_LEN, MAX_PASSWORD_BYTES}` |
| Username length | ≤ 150 | `caravel_admin::auth::MAX_USERNAME_LEN` |
| Audit value clipping | 1000 chars | `caravel_admin::audit` |
| Rate limiter key table | 10 000 keys, fail-closed | `caravel_http::RateLimiter` |

## Build time

| Switch | Effect |
|---|---|
| `frontend/dist/index.html` present | UI embedded (debug and release alike) |
| `CARAVEL_ALLOW_MISSING_ADMIN_UI=1` | Lets a **release** build proceed without the UI (`/admin/` returns 503). Debug builds only warn. |
| `cargo build --release` | Required for production: debug builds are unoptimised and include debug info |

## Database connection

`caravel_orm::connect(url)` picks SQLite or PostgreSQL from the URL scheme, sets a 5 s connect timeout, disables SQL statement
logging, switches SQLite file databases to WAL, and caps SQLite in-memory databases to one pooled connection (otherwise each
connection would see its own empty DB). PostgreSQL uses sqlx's default pool. The pool size is SeaORM's default (**one connection for SQLite files**, ten for PostgreSQL) unless
`--db-max-connections` / `caravel_orm::connect_with_pool` says otherwise.

## Test environment variables

| Variable | Effect |
|---|---|
| `CARAVEL_TEST_DATABASE_URL` | a PostgreSQL URL with `CREATEDB` rights: every test gets its own fresh database there instead of a SQLite file |
| `CARAVEL_TEST_REDIS_URL` | enables the Redis-backed tests (skipped with a message otherwise; CI fails if any are skipped) |
| `CARAVEL_TEST_REDIS_TLS_URL` | enables the `rediss://` tests the same way; with a self-signed server certificate, trust it via `SSL_CERT_FILE` (CI starts such a Redis on every leg — see the "Start a TLS Redis" steps in `.github/workflows/ci.yml`) |
| `SMOKE_DATABASE_URL`, `SMOKE_REDIS_URL` | the smoke script uses an empty PostgreSQL database / also exercises `worker` |
| `E2E_DATABASE_URL` | the Playwright run uses an empty PostgreSQL database |

## Not configurable yet

TLS (use a proxy), TLS to Redis (`rediss://` is unsupported), Argon2 parameters, CSP contents, session cookie name, per-page
defaults from the client, the schedule of the built-in worker jobs, sessions in Redis. See [roadmap.md](roadmap.md).

## `RestConfig` (REST framework)

Passed to `RestRouter::build`. Full guide: [rest-framework.md](rest-framework.md), docs: [rest-openapi.md](rest-openapi.md).

| Field | Default | Meaning |
|---|---|---|
| `title`, `description` | `"Caravel REST API"`, none | OpenAPI `info` |
| `prefix` | `/api` | API path prefix (required; leading slash, no trailing slash) |
| `version` | `Some("v1")` | URL version segment (`/api/v1/...`); `None` for none |
| `api_version` | `1.0.0` | OpenAPI `info.version` |
| `trailing_slash` | `Never` | `Never` (`/posts`) or `Always` (`/posts/`); the other form is a 404 Problem |
| `docs.enabled` | `true` | `false` removes `/docs` and `/openapi.json` (404) |
| `docs.ui_path`, `docs.spec_path` | `/docs`, `/openapi.json` | where Swagger UI and the document are served |
| `docs.access` | `Authenticated` | who may fetch the document: `Public`, `Authenticated`, `Admin` |
| `session_cookie_name`, `csrf_header` | `caravel_admin_session`, `X-CSRF-Token` | shown in the document's security schemes (documentation only) |

Per resource (`ModelResource`): `permission`, `scope`, `object_permission`, `query_spec`, `pagination` (default 25, max 100 per page).
Per ViewSet: `operations(...)`, `if_match(IfMatch::Required | Optional)`. The blog example additionally reads `BLOG_API_DOCS=off|public|authenticated|admin`
(or `api_docs` in `blog.toml`) and, in debug builds, `BLOG_RELOAD_TEMPLATES=true` (templates and static files, [web.md](web.md)); any other value stops the server at startup. `BLOG_MEDIA_DIR` is the directory for uploaded files ([media.md](media.md)).

Password reset links by mail need both of these in the blog (without `BLOG_SMTP__*` it does not offer them):

| Variable | Meaning |
|---|---|
| `BLOG_PUBLIC_URL` | the address visitors use, such as `https://blog.example.com`; `http://` only for this machine |
| `BLOG_SMTP__HOST`, `BLOG_SMTP__FROM` | mail server and sender address, required |
| `BLOG_SMTP__SECURITY` | `starttls` (default), `tls`, or `plaintext` for a server on this machine |
| `BLOG_SMTP__PORT` | default: 587, 465 or 25, by `security` |
| `BLOG_SMTP__USERNAME`, `BLOG_SMTP__PASSWORD` | both or neither |
