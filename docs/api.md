# Admin HTTP API

> This page is the **admin** API. The REST framework for application APIs (`/api/v1/...`, Problem Details errors) is documented in [rest-framework.md](rest-framework.md).

Base path: `/admin/api`. All bodies are JSON; requests with a body must send `Content-Type: application/json`
(anything else is **415**). Every response carries the security headers listed in ADR-0006.

## Authentication and CSRF

| Method & path | Body / headers | Response |
|---|---|---|
| `POST /login` | `{"username","password"}` | `200 {"user":{"username"},"csrf_token"}` + `Set-Cookie: caravel_admin_session=…; Path=/admin; HttpOnly; SameSite=Lax[; Secure]`. `401` on failure (same body for unknown user, inactive user and wrong password). `429` + `Retry-After` when rate-limited. `403` if `Origin` is present and not trusted. |
| | | `202 {"totp_required":true,"challenge","expires_in"}` when the password is right and the account has [two-factor login](#two-factor-login): nobody is signed in yet, no cookie is set |
| `POST /login/totp` | `{"challenge","code"}` or `{"challenge","recovery_code"}` | `200` with the same body and cookie as `POST /login`. `401`: the challenge is unknown, expired or used, or the account changed; sign in again. `403`: the code is wrong or was used before; the challenge stays usable. `429` + `Retry-After` when rate-limited |
| `POST /logout` | session cookie + `X-CSRF-Token` | `204`, clears the cookie, deletes the session server-side. Also for accounts without `is_staff` |
| `GET /session` | session cookie | `200 {"user","csrf_token","permissions":{"is_superuser","models":{slug:[actions]}}}` |

Applications can offer the same sign-in and sign-out as HTML pages for every account: [web.md](web.md#sign-in-sign-out-and-forgotten-passwords).

Every other endpoint requires the session cookie (**401** otherwise) **and** a staff account (**403** otherwise: a
valid session belonging to a non-staff account cannot reach `/admin/` at all — ADR-0021). Every non-GET request
additionally requires `X-CSRF-Token: <csrf_token>` (**403** otherwise) and, if the browser sends `Origin`, it must match
`Host` or be listed in `trusted_origins` (**403**).

## Accounts

`GET /account` returns the signed-in account (without the password hash) and an `ETag`.
`PUT /account/password` accepts `{ "current_password": "...", "new_password": "..." }` with `If-Match`
and `X-CSRF-Token`. The old password is checked server-side; the new one follows the same policy as
`createsuperuser`. A successful change returns **204** and revokes other sessions on that account.
`PUT /account/email` accepts `{ "current_password": "...", "email": "..." }` (`null` removes the address), also with `If-Match` and
`X-CSRF-Token`, and returns **204**. It needs the password because reset links are mailed there.

An address is optional, belongs to one account (**400** when it is taken) and is stored in lower case. It is not verified. Changing
it, or the password, ends the account's outstanding reset links.

Only superusers may manage other accounts:

| Method & path | Body / headers | Response |
|---|---|---|
| `GET /users` | session | `{"results":[{id,username,email,is_active,is_staff,is_superuser,totp_enabled,created_at,grants: [{model,action}]}]}` |
| `POST /users` | `{username,password,email?}` + CSRF | **201**, staff account (may sign in to `/admin/`) with no grants |
| `GET /users/{id}` | session | account + current `ETag`; **404** when missing |
| `PUT /users/{id}` | `{is_active,grants:[{model,action}],email?}` + CSRF + `If-Match` | **200** + new `ETag`; replaces grants atomically, rejects unknown model/action. Without `email` the address stays; `null` removes it |
| `PUT /users/{id}/password` | `{new_password}` + CSRF + `If-Match` | **204**, revokes the target's sessions |
| `DELETE /users/{id}/totp` | CSRF + `If-Match` (the account's `ETag`) | **204**, removes the target's two-factor login and revokes its sessions; **404** when it has none, **400** for your own account |

Account changes require a single strong `If-Match` (**428** if absent, **412** if stale). You cannot deactivate
your own account. Passwords never appear in account responses or audit details. Account mutations and their audit
entries share a transaction; login/logout and CLI changes are still logged best-effort.

## Two-factor login

Optional, per account (M4-06, ADR-0021): six-digit codes from an authenticator app (RFC 6238, SHA-1, 30-second steps), and
ten recovery codes. Every staff account manages its own:

| Method & path | Body / headers | Response |
|---|---|---|
| `GET /account/totp` | session | `{"enabled","enabled_at","recovery_codes_remaining"}` + `ETag` |
| `POST /account/totp` | `{current_password}` + CSRF | **201** `{"secret","otpauth_uri","qr":{"size","path"},"expires_at"}` + `ETag`. A new secret, shown once; nothing changes until it is confirmed, within ten minutes. `qr` is the URI as an SVG path of dark modules. **400** when already enabled |
| `PUT /account/totp` | `{code}` + CSRF + `If-Match` | **200**, the status plus `recovery_codes`, shown once. The account's other sessions end. **403** for a wrong code, **404** when nothing was started |
| `DELETE /account/totp` | `{current_password}` and one of `code`, `recovery_code` + CSRF + `If-Match` | **204**; **403** for a wrong password or code, **404** when not enabled |

Login is then two steps: `POST /login` answers **202** with a `challenge` that is valid for five minutes, and
`POST /login/totp` exchanges it, with a code, for a session. The challenge is not a session and opens nothing else. It ends
when it is used, and when the account is deactivated, deleted or gets another password. Each code and each recovery code works
once, and a code older than the last accepted one is refused. Codes are accepted one step (30 seconds) early or late.

Wrong codes are limited per account and per address, with the limits and window of the login. All endpoints above share the
account's budget; only a right code refills it, not a new login. Audited: `totp_enrolment_started`, `totp_enabled`,
`totp_disabled`, `totp_reset`, `totp_failed` (`detail.during`: `login`, `enable` or `disable`), `login_code_required` (the
password was right), and `recovery_code_used` with the number left. The `login` entry of such an account has
`detail.second_factor`.

## Password resets

Single-use recovery tokens (M4-07). A token is a 256-bit secret presented as `cr_…`; only its SHA-256 is stored, it
expires one hour after issuance (server-fixed), and it is redeemed exactly once.

| Method & path | Body / headers | Response |
|---|---|---|
| `POST /password-resets` | `{"username"}` + CSRF, superuser session | **201** `{"id","token","user_id","username","created_at","expires_at"}` — the plaintext exists exactly once, here; **400** for an unknown or inactive owner (one generic body either way); **429** + `Retry-After` when rate-limited |
| `POST /reset-password` | `{"token","new_password"}` — public: no session, no CSRF, no `If-Match` | **204**; one generic **400** for invalid, expired, already-used and forged tokens (not an account-existence oracle); **429** + `Retry-After` when rate-limited; **403** on a cross-origin `Origin` |

Issuance here supersedes the account's outstanding tokens. The exchange checks the new password against the same policy as
`createsuperuser` **before** consuming the token (a rejected password does not burn it), then replaces the password and
destroys every session of the account — in the same transaction as the `password_reset` audit row (detail
`{"via":"reset_token"}` distinguishes it from a superuser's direct reset). The exchange deliberately does not check
`is_active`: a token issued while the account was active stays redeemable after deactivation (the account still cannot
sign in).

These endpoints mail nothing. An application with [public account pages](web.md#sign-in-sign-out-and-forgotten-passwords) and a mail
server lets people ask for a link themselves; such a request is audited as `reset_token_requested` and does not end earlier links.
A changed address is audited as `email_changed` with the old and the new one.

## Groups

Groups bundle `(model, action)` grants; a member's effective permissions are their direct grants plus every grant of
each group they belong to (ADR-0020), merged on every request. Superusers only; the CLI commands (`creategroup` …)
manage the same tables.

| Method & path | Body / headers | Response |
|---|---|---|
| `GET /groups` | session | `{"results":[{id,name,created_at,grants:[{model,action}],members:[{id,username}]}]}` |
| `POST /groups` | `{name}` + CSRF | **201** + `ETag`; empty group. Names are 1–100 characters of `[a-z0-9_-]`; duplicates are **400** |
| `GET /groups/{id}` | session | group + current `ETag`; **404** when missing |
| `PUT /groups/{id}` | `{grants:[{model,action}],members:[account ids]}` + CSRF + `If-Match` | **200** + new `ETag`; replaces grants and members atomically; unknown model, action or account is **400** |
| `DELETE /groups/{id}` | CSRF + `If-Match` | **204**; removes memberships and grants explicitly in the same transaction |

The `ETag` covers the group's grants and members, so a concurrent change to either invalidates a fetched version
(**412**). Members may be superusers (the grants add nothing for them) or inactive accounts. Group mutations write
`group_created`, `group_updated` (`detail.before` / `detail.after`) or `group_deleted` in the same transaction.

## Tokens (superusers only)

Bearer / API tokens for REST clients and scripts (M4-04, ADR-0021): a 256-bit random secret, stored as SHA-256,
presented as `Authorization: Bearer cv_<8-char prefix>_<secret>`. A token acts **as its owner** — the owner's grants,
groups, `is_staff` and `is_active` are re-read on every request, and a token never widens authority. These endpoints
themselves authenticate with a session: bearer headers on `/admin/` routes are ignored.

| Method & path | Body / headers | Response |
|---|---|---|
| `GET /tokens` | session | `{"results":[{id,user_id,name,prefix,created_at,expires_at,last_used_at,revoked_at}]}` |
| `POST /tokens` | `{username, name, ttl_seconds}` + CSRF | **201** + `ETag`; the plaintext secret is returned as `token` **exactly once, in this response** — it is never stored or shown again. `name` is 1–100 characters; `ttl_seconds` is 1–315 360 000 (10 years); an unknown or inactive owner is **400**; issuance is rate-limited per client address like logins |
| `GET /tokens/{id}` | session | the token's lifecycle view + current `ETag`; **404** when missing |
| `DELETE /tokens/{id}` | CSRF + `If-Match` | **204**; revocation is effective on the token's next request. Idempotent: re-revoking keeps the original `revoked_at` and adds no second audit row |

Expiry is absolute (`created_at + ttl_seconds`); an expired token is **401** and audited (`token_expired_use`), while
use after revocation is **401** without an audit row (ADR-0021). Failed lookups are rate-limited, not audited.

## Own sessions (every staff account)

Session self-service (M4-08): every staff account lists and revokes **its own** sessions — there is no cross-account
view, and another account's session id is **404** (existence is not revealed), exactly like the model surface.

| Method & path | Body / headers | Response |
|---|---|---|
| `GET /sessions` | session | `{"results":[{id,created_at,last_seen_at,expires_at,current}]}`, oldest first; `current` marks the session the calling request authenticated with |
| `GET /sessions/{id}` | session | the session's lifecycle view + current `ETag`; **404** when missing or belonging to another account |
| `DELETE /sessions/{id}` | CSRF + `If-Match` | **204**; the revoked session is **401** on its very next request. Revoking your *current* session is allowed: it signs you out here and now. A replayed `DELETE` is **404** (the row is destroyed, not marked) |

The lifecycle view never contains the session secret or the CSRF token. Revocation is audited as `session_revoked`
(`detail.before` = the revoked row's lifecycle), in the same transaction as the delete.

## Models

| Method & path | Response |
|---|---|
| `GET /models` | `{"models":[ModelMeta…],"permissions":{…}}` — only models the caller may `view` |
| `GET /models/{slug}` | `ModelMeta` |

`ModelMeta`: `name, slug, verbose_name, verbose_name_plural, fields[], nested[]`.
`FieldMeta`: `name, label, kind (integer|string|text|boolean|date|time|datetime|decimal|enum|uuid|json), max_length,
max_digits, decimal_places, min_value, max_value, pattern, choices, nullable, primary_key, auto, editable, blank,
sortable, filterable, searchable, foreign_key, unique`.

## Records

| Method & path | Permission | Headers | Response |
|---|---|---|---|
| `GET /models/{slug}/records` | view | — | `200 {"results":[…],"total","page","per_page"}` |
| `POST /models/{slug}/records` | add | | `201` record + `ETag` |
| `GET /models/{slug}/records/{id}` | view | `If-None-Match` optional | `200` record + `ETag`, or empty `304` when unchanged |
| `PUT /models/{slug}/records/{id}` | change | `If-Match` **required** | `200` record + new `ETag`; full replacement, all required fields |
| `PATCH /models/{slug}/records/{id}` | change | `If-Match` **required** | `200` record + new `ETag`; only supplied fields |
| `DELETE /models/{slug}/records/{id}` | delete | `If-Match` **required** | `204` |
| `GET /models/{slug}/records/{id}/files/{field}` | view | — | `200` the file; **404** when there is none |
| `PUT /models/{slug}/records/{id}/files/{field}` | change | `If-Match` **required**; `multipart/form-data` with one part `file` | `200` record + new `ETag` ([media.md](media.md)) |
| `DELETE /models/{slug}/records/{id}/files/{field}` | change | `If-Match` **required** | `200` record + new `ETag` |
| `PATCH /models/{slug}/records/bulk` | change | body: `{items:[{id,etag}],changes:{…}}` | `200 {updated,results}`; atomic partial update of 1–100 records |
| `DELETE /models/{slug}/records/bulk` | delete | body: `{items:[{id,etag}]}` | `200 {deleted}`; atomic deletion of 1–100 records |
| `GET /models/{slug}/records/bulk/matching?<filters>` | view | — | `200 {count}` + `ETag` of the set |
| `PATCH /models/{slug}/records/bulk/matching?<filters>` | view and change | `If-Match` **required**; body: `{changes:{…}}` | `200 {updated,results}`; atomic partial update of every match |
| `DELETE /models/{slug}/records/bulk/matching?<filters>` | view and delete | `If-Match` **required** | `200 {deleted}`; atomic deletion of every match |

Each bulk item carries the quoted strong ETag returned by its current record response. IDs must be unique. Permission,
validation, conditional SQL and an audit row run for every target inside one transaction; any missing, stale, invalid or
undeletable target rolls back the entire request. The admin UI refreshes selected rows before showing its update/delete
confirmation. Bulk update changes only one UI-selected field, while direct API clients may submit any normal allowlisted
PATCH body. Bulk requests also require the normal session cookie and CSRF token.

A bulk update contains an `items` array and one shared `changes` object. Each `etag` string contains the complete quoted ETag
header returned for that record. The response includes every resulting full record and the number whose values changed. A
no-op target remains in `results` but does not increment `updated` or create an audit row. Bulk delete uses only `items` and
returns the committed deletion count.

### Bulk operations on every match

`/records/bulk/matching` works on all records that match a query instead of a list of ids. The query string takes the
list's `q` and `filter.*` parameters (below) with the same allowlists; without any, every record matches. `page`,
`per_page`, `sort`, a repeated `q` and unknown parameters are **400**.

1. `GET` returns the number of matches and an `ETag` for the set. The ETag is a hash of the ETags of all matching records:
   it changes when a record enters or leaves the set, or when any field of a record in it changes.
2. `PATCH` or `DELETE` with the same query and that ETag in `If-Match` evaluates the set again. If it is no longer the
   counted one, the answer is **412** and nothing is written. Missing `If-Match` is **428**.

* **More than 100 matches are refused as a whole** (**400**) by all three methods; nothing is truncated. A set that has
  grown past the bound since it was counted is also this 400. Writing to an empty set is **400**.
* The set is read just before the transaction starts, and each write is conditional on the record as it was read. A record
  edited or deleted in between is a 412 for the whole request. A record that starts to match in between is not touched.
* Writes, audit rows and responses are those of the bulk endpoint above, in one transaction.
* Row policies apply: hidden records are neither counted nor touched. A record the caller may read but not write makes
  the whole request a **404**, as in the bulk endpoint above.
* The view grant is needed for the writes too, because filters and search reveal what records contain.

In the admin UI, select a whole page and choose *Select all N matching*. The dialog shows the number the server counted;
after a 412 it asks you to count again and confirm the new number.

### Nested records on create

A create body may also carry nested child records, but only for parents whose model declares them
(`#[admin(nested = "child_slug")]`, see [models.md](models.md#nested-relation-writes)): the body then takes
`{"child_slug": [ {…}, … ]}` (at most 100 objects per relation) alongside the parent's own fields. Parent and children
are created in one transaction with one audit row each; the parent's primary key is injected into the child's foreign
key, overwriting any client-supplied value. Each child passes the same permission guard (404 unregistered or unviewable,
403 viewable but not addable), checked before anything is written. The nested key is create-only: `PUT`/`PATCH` reject
it as an unknown field (422), and a malformed shape (not an array of objects, or over the bound) is a 422 keyed by the
child's slug.

### List query parameters

| Parameter | Meaning | Rules |
|---|---|---|
| `page` | 1-based page | ≥ 1 |
| `per_page` | page size | 1 … 100 (default 25) |
| `sort` | `field` ascending or `-field` descending | field must be `sortable`; default `-<pk>`; ties broken by pk |
| `q` | search over all `searchable` fields | backend full-text phrase search when the model declares `full_text` — list results are relevance-ranked (SQLite bm25, PostgreSQL `ts_rank`) unless an explicit `sort` is given; otherwise case-insensitive substring search (`%`, `_`, `\` are literal) |
| `filter.<field>` | exact match | field must be `filterable`; repeat the parameter to match any supplied value (`IN` semantics) |
| `filter.<field>__gte`, `filter.<field>__lte` | inclusive range | integer, decimal, date, time and date-time fields only; bounds are parsed to the field's type |

Any other parameter, unsupported operator, duplicated range bound, malformed value or field outside the allowlist is **400**.

The `total` in a list response is memoized per query shape for about a second (`caravel_core::CountCache`); writes through the
API invalidate it after commit, so a concurrent or out-of-band write can leave `total` stale for up to that window. The records
themselves are always read fresh.

### Permissions semantics

* Unknown slug, or the caller holds neither `view` nor the requested action → **404** (existence not revealed).
* Caller can `view` but lacks the requested action → **403**.
* Superusers hold every action on every model.

### Concurrency

* Reads return `ETag: "<32 hex>"` — a hash of the record's current field values.
* A retrieve may send `If-None-Match`; a current strong or weak validator, a matching list item, or `*` returns an empty
  **304** with the current `ETag`.
* `PUT`/`PATCH`/`DELETE` must send `If-Match: "<etag>"`. Missing → **428**. `*`, lists, unquoted or non-hex → **400**.
  Stale → **412** and nothing is written. The write itself is a single conditional SQL statement, so two clients
  holding the same ETag cannot both succeed.
* After a 412 the admin UI's edit dialog loads the current version and lists every field that differs: the value you
  started from, yours, and the current one. A field changed on one side only is settled automatically and shown; a field
  changed on both sides needs your choice. You then check the form and save with the new `ETag`; another conflict works
  the same way. *Load latest version* discards your input instead. If the record was deleted, your input stays on screen.

## Audit log (superusers only)

`GET /audit` → `{"results":[{id, at, username, event, model, record_id, detail}], total, page, per_page}`,
newest first; `at` is in Unix seconds (UTC). Non-superusers get **403**.

| Parameter | Meaning | Rules |
|---|---|---|
| `page`, `per_page` | paging | as for record lists |
| `username` | who did it (for a failed login: the name that was tried) | exact, case-sensitive; 1–150 characters |
| `model` | model slug | exact, case-sensitive; 1–100 characters; it need not be registered any more |
| `event` | one of the events below, or an application's own | exact, case-sensitive; 1–40 characters |
| `from`, `to` | time range, **both ends inclusive** | RFC 3339 with an offset: `2026-01-31T09:00:00Z` or `…+03:30` (send `+` as `%2B`) |

Filters combine with AND, and `total` counts the matches. An unknown, repeated, empty, overlong or malformed parameter,
one with a control character, or a `from` later than `to` is **400**. The admin UI takes times in the browser's time zone,
to the minute, and includes the whole last minute.

Events: `login`, `login_failed`, `logout`, `create` (`detail.after`), `update` (`detail.changes = {field: {from, to}}`),
`delete` (`detail.before`), `user_created`, `superuser_created`, `permission_granted`, `permission_revoked`,
`group_created`, `group_deleted`, `group_updated` (admin API: `detail.before` / `detail.after`),
`group_permission_granted` (`detail.actions`), `group_permission_revoked` (`detail.actions`), `group_joined`,
`group_left` (CLI), `token_created`, `token_revoked` (admin API: `detail.before`), `token_expired_use`,
`session_revoked` (admin API: `detail.before`).
Long string values are clipped to 1000 characters. Passwords and tokens are never recorded.

## OpenAPI and Swagger UI

* `GET /admin/api/openapi.json` — an **OpenAPI 3.0.3** description generated from the registered models' metadata. Needs a
  session. It lists only the models and operations *your account* may use; the audit endpoint appears for superusers only.
  Per model you get concrete paths and schemas (`Post`, `PostInput`, `PostPatch`, `PostPage`), with `maxLength`, `readOnly`,
  `nullable`, required fields, the `sort` enum and the allowed `filter.<field>` and `q` parameters.
* `GET /admin/api/docs/` — Swagger UI (assets are embedded in the binary; no network needed). The page is static and public;
  the document it loads is not. Sign in at `/admin/` first: *Try it out* uses your session cookie. Swagger UI cannot set the
  HttpOnly cookie itself, and non-GET requests need the `X-CSRF-Token` from `GET /session`.
* Only this API is described; routes your application adds are not.
* The docs subtree has a slightly looser Content-Security-Policy (inline styles, which Swagger UI requires); every other
  route keeps the strict one.

## Errors

```json
{ "error": { "code": "validation_error", "message": "The submitted data is invalid.",
             "fields": { "title": ["This field may not be blank."], "__all__": ["…"] } } }
```

| Status | `code` | When |
|---|---|---|
| 400 | `bad_request` | malformed JSON, bad query parameter, bad `If-Match` syntax, a bulk operation over its bound |
| 401 | `unauthorized` | no/invalid/expired session; failed login |
| 403 | `forbidden` | CSRF or Origin failure; lacking permission on a viewable model; audit log as non-superuser |
| 404 | `not_found` | unknown route, slug, id, or a model the caller cannot see |
| 412 | `precondition_failed` | `If-Match` does not match the current record or set of records |
| 413 | `payload_too_large` | body over 1 MiB, or an uploaded file over the field's `max_bytes` |
| 415 | `unsupported_media_type` | missing `Content-Type: application/json`, or an upload that is not `multipart/form-data` |
| 422 | `validation_error` | per-field problems in `fields`; or, under `__all__`, a database constraint the client violated (duplicate unique value, missing referenced record, deleting a record that is still referenced) |
| 428 | `precondition_required` | update/delete without `If-Match` |
| 429 | `rate_limited` | login attempts exhausted; see `Retry-After` |
| 500 | `internal_error` | generic; details are only in the server log |

## Public example endpoint (blog only)

`GET /api/posts` — newest 25 published posts, unauthenticated. Part of the example application and the benchmark,
not of the admin.

## Mounting extra API trees in the admin

`AdminSite::merge_api(router)` merges a `Router<AdminState>` into the admin's router, so its routes get the admin's
base layers. Handlers use the exported `Authed` extractor for session/CSRF authentication, and
`caravel_admin::if_match` for the `If-Match` rules (428/400). The `merge_api` extension point is groundwork for the
jobs dashboard (M4-22).

### Jobs dashboard (superusers)

Mounted by `caravel_tasks::jobs::router`; absent unless the project merges it and the server has `--redis-url`.

| Method and path | Returns |
|---|---|
| `GET /admin/api/jobs` | `{queues: [{name, pending, running, done, failed, workers}], schedules: [{name, cron, next_run}]}` for this application's queue namespace |
| `GET /admin/api/jobs/runs?queue=&status=&page=` | 25 runs, newest first: `{id, status, attempts, enqueued_at, started_at, finished_at, duration_secs, error, version}`. `status` is `done` (default), `failed`, `running` or `pending`; `page` 1–100 |
| `POST /admin/api/jobs/retry` | 200. Body `{"queue": …, "task_id": …}` plus `If-Match: "<version>"`; revives a dead run (resets `attempts`, re-enqueues it) |
| `DELETE /admin/api/jobs/runs?queue=&task_id=` | 200 with `If-Match: "<version>"`; cancels a pending run (files it as `Killed` in the dead set, revivable by retry) |

401 without a session, 403 for non-superusers, 404 for a queue that is not registered in the namespace or an
unknown/malformed `task_id`, 400/422 for a bad `page`, `status`, `If-Match` or `task_id`, 428 without `If-Match`,
412 when the version no longer matches, 429 when a user exceeds 60 mutations per 15 minutes. Payloads are never
returned and `error` is truncated to 300 characters. Mutations write an audit row (`job_retry`/`job_cancel`).

`pending` counts the jobs waiting to run — apalis files every pushed job in the queue's `scheduled` sorted set and
the `active` list is transient staging, so "pending" is their union; a failed run awaiting its retry backoff is
pending as well (only its `attempts` count differs). `version` is the hex of the run's canonical state string
(`status|attempts|done_at`) and is the `If-Match` token for mutations (sent quoted, as any ETag is).
