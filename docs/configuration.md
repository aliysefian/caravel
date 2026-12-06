# Configuration

Caravel has deliberately few knobs. Everything below is the complete list.

## Runtime: command-line flags and environment

| Setting | Where | Default |
|---|---|---|
| Database URL | `--database-url` / `DATABASE_URL` | `sqlite://db.sqlite3?mode=rwc` |
| Bind address | `runserver --addr` | `127.0.0.1:8000` |
| Behind TLS proxy | `runserver --behind-tls-proxy` | off (non-loopback bind refused) |
| Trusted origins | `runserver --trusted-origin` (repeatable) | none |
| Log filter | `RUST_LOG` | `info,sqlx=warn` |

## `AdminConfig` (library users)

Passed to `AdminSite::new(db, config)`; the CLI builds it from the flags above and leaves the rest at defaults.

| Field | Default | Meaning |
|---|---|---|
| `secure_cookies: bool` | `false` (`true` with `--behind-tls-proxy`) | `Secure` attribute on the session cookie. Must be true whenever users reach the admin over HTTPS. |
| `trusted_origins: Vec<String>` | `[]` | Extra `Origin` values accepted for login and state-changing requests |
| `session_idle_timeout: Duration` | 2 h | Session ends after this much inactivity |
| `session_max_age: Duration` | 12 h | Session ends this long after login regardless |
| `login_attempts_per_ip: usize` | 20 | per `login_window`, keyed by peer address |
| `login_attempts_per_user: usize` | 5 | per `login_window`, keyed by lower-cased username (first 150 chars) |
| `login_window: Duration` | 15 min | sliding window for both limits |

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

`caravel_orm::connect(url)` sets a 5 s connect timeout, disables SQL statement logging, switches file databases to
WAL, and caps in-memory databases to one pooled connection (otherwise each connection would see its own empty DB).

## Not configurable yet

TLS (use a proxy), Argon2 parameters, CSP contents, session cookie name, per-page defaults from the client, external
session or rate-limit stores. See [roadmap.md](roadmap.md).
