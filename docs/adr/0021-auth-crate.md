# ADR-0021: A ninth crate, `caravel-auth`, for identity beyond the admin

**Status:** Accepted (2026-12-13). Gates tasks M4-01…M4-08 in [docs/tasks.md](../tasks.md).

## Context

Accounts, sessions, grants and groups live in `caravel-admin` (ADR-0006, ADR-0010, ADR-0020). ADR-0001 called this
"a deliberate simplification that should be revisited if non-admin authentication is added", and ADR-0015 kept REST
independent of the admin by routing all identity through three traits in `caravel-http` (`Principal`, `Authenticator`,
`AuditSink`). M4 needs exactly what the simplification excluded:

* callers that are not staff (application users who must never see `/admin/`);
* credentials that are not a browser session: `Authorization: Bearer` tokens for REST clients and scripts;
* a second factor (TOTP) and an account-recovery flow;
* the same identity for the admin, REST and, in M5, server-rendered pages.

Doing this inside `caravel-admin` would make every application that wants login depend on the admin UI's crate (React
assets included) and would invert the dependency rule that `rest` never depends on `admin`.

## Decision

### One new crate: `caravel-auth` (the ninth)

```
caravel-auth  → core, http, orm        (argon2, rand, sha2, totp-rs; owns the identity tables and migrations)
caravel-admin → core, http, auth       (consumer: account UI, `Authed` extractor, permission guard)
caravel-cli   → admin, auth, …         (user, grant, group and token commands move here)
caravel-rest  → core, http, orm        (UNCHANGED: still only `caravel_http` traits)
```

`caravel-auth` provides: the account model (`id`, `username`, `password_hash`, `is_active`, `is_staff`, `is_superuser`,
timestamps), sessions, direct grants, groups and memberships (ADR-0020's tables, adopted as they are), API tokens, TOTP
enrolment, recovery tokens; `Permissions::load` (the single merge seam) and two `Authenticator` implementations:
`SessionAuthenticator` (what `AdminSite::authenticator()` returns today) and `BearerAuthenticator`. A `CompositeAuthenticator`
tries bearer first, then session, and rejects a request that presents both.

### Migrations keep their names

Applied migration names are persisted in user databases (AGENTS.md). The existing `m2026…_caravel_admin_*` migration
modules move into `caravel-auth` **unchanged**, names included; new tables (`auth_tokens`, `auth_totp`, `auth_recovery`)
get new stable names. `caravel-admin` re-exports them so `migrations()` in existing projects keeps compiling.

### `is_staff` gates the admin

A new boolean, defaulting to `true` for rows that exist when the column is added (today every account is an admin
account) and to `false` for accounts created by `createuser` unless `--staff` is given. A valid session without
`is_staff` is a **403** on every `/admin/` route (the user is authenticated, so 401 would be wrong; the admin's
existence is public). REST policies are unaffected: `IsAuthenticated` means any active account; `IsAdmin` means
`is_staff`; `ModelPermissions` keeps using grants.

### Bearer tokens

* Secret: 32 random bytes, presented as `cv_<prefix>_<base64url>`; the database stores the 8-character prefix (lookup) and the
  SHA-256 of the whole secret; the clear text is shown exactly once at creation.
* Attributes: owner, name, `expires_at` (required; CLI default 90 days, maximum configurable), `last_used_at`, `revoked_at`.
* Authority: a token acts **as its owner** — the owner's grants, groups, `is_staff` and `is_active` are re-read on every
  request, so deactivating a user or revoking a grant also stops every token immediately (the same immediacy ADR-0010
  tests for sessions). Tokens never widen authority; scoped tokens are a later decision.
* CSRF: not required for bearer requests (no ambient credential). A request carrying both a bearer token and a session
  cookie is rejected (400) rather than guessed.
* Issuance and failed lookups are rate-limited with the existing `RateLimit` (process-local or Redis). Creation, use after
  expiry and revocation are audited; successful use is not (it would write a row per request) — `last_used_at` is
  updated at most once per minute.

### TOTP (optional, per account)

RFC 6238, 30-second steps, one step of skew. Enrolment stores the secret only after the user confirms one valid code;
ten single-use recovery codes are stored hashed. Login becomes two steps when TOTP is enabled: password → a short-lived
(5 minutes) server-side pre-auth state → code → session. A used `(account, step)` pair is remembered to prevent replay.
Disabling TOTP requires the current password and is audited. Superusers can reset a user's TOTP (audited).

*Amended 2026-12-29, when it was built (M4-06):* disabling also needs a current code or a recovery code, so a stolen password alone
cannot remove the second factor. Instead of remembering used pairs, the newest accepted step is stored and only newer ones are
accepted, which also refuses an older code that was never used.

### Recovery

A superuser or the CLI issues a single-use reset link (hashed token, 1-hour expiry); consuming it sets a new password,
revokes other sessions and is audited. Delivery is out of band until M5's email backend exists (M5-05), at which point
self-service "forgot password" becomes a thin layer over the same tokens.

*Built 2026-12-31 (M5-13):* see [ADR-0029](0029-accounts-on-public-pages.md).

## Alternatives considered

* **Keep everything in `caravel-admin`.** Rejected: forces the admin crate on every application with login and breaks
  the `rest` boundary the moment REST needs token lookup.
* **A generic `Authenticator` only, identity left to the application.** Rejected: every application would re-implement
  hashing, sessions, tokens and TOTP — the exact code where mistakes matter most, and the admin must be able to rely on it.
* **JWTs.** Rejected for the first version: revocation requires a deny-list anyway, and opaque tokens with a database
  lookup match the per-request grant loading the rest of the framework already does.
* **OAuth 2 / OIDC provider.** Out of scope; an OIDC *client* (log in with an external IdP) is a possible later ADR.

## Consequences

* AGENTS.md changes from eight to nine framework crates; ADR-0001's graph gains `auth`.
* `rest` still depends on neither `admin` nor `auth`; `caravel_http`'s traits remain the contract.
* The admin's account screens become consumers; the account tables stop being "admin" tables in name only (table names
  are not renamed).
* Two new rate-limited, audited client inputs (tokens, TOTP codes) and one new header path (`Authorization`) — each
  needs hostile-case tests on both databases (AGENTS.md).

## Verification (what "done" means)

Full matrix on SQLite and PostgreSQL: admin suite unchanged and green after the move; non-staff session → 403 on
`/admin/*` and normal REST access; token lifecycle (create once, use, expire, revoke, owner deactivated, wrong prefix,
truncated secret, token + cookie together); TOTP enrolment/replay/recovery-code paths; recovery token single use;
`scaffold_e2e` still compiles a generated project; Playwright for the token and TOTP screens.
