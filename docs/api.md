# Admin HTTP API

> This page is the **admin** API. The REST framework for application APIs (`/api/v1/...`, Problem Details errors) is documented in [rest-framework.md](rest-framework.md).

Base path: `/admin/api`. All bodies are JSON; requests with a body must send `Content-Type: application/json`
(anything else is **415**). Every response carries the security headers listed in ADR-0006.

## Authentication and CSRF

| Method & path | Body / headers | Response |
|---|---|---|
| `POST /login` | `{"username","password"}` | `200 {"user":{"username"},"csrf_token"}` + `Set-Cookie: caravel_admin_session=…; Path=/admin; HttpOnly; SameSite=Strict[; Secure]`. `401` on failure (same body for unknown user, inactive user and wrong password). `429` + `Retry-After` when rate-limited. `403` if `Origin` is present and not trusted. |
| `POST /logout` | session cookie + `X-CSRF-Token` | `204`, clears the cookie, deletes the session server-side |
| `GET /session` | session cookie | `200 {"user","csrf_token","permissions":{"is_superuser","models":{slug:[actions]}}}` |

Every other endpoint requires the session cookie (**401** otherwise) **and** a staff account (**403** otherwise: a
valid session belonging to a non-staff account cannot reach `/admin/` at all — ADR-0021). Every non-GET request
additionally requires `X-CSRF-Token: <csrf_token>` (**403** otherwise) and, if the browser sends `Origin`, it must match
`Host` or be listed in `trusted_origins` (**403**).

## Accounts

`GET /account` returns the signed-in account (without the password hash) and an `ETag`.
`PUT /account/password` accepts `{ "current_password": "...", "new_password": "..." }` with `If-Match`
and `X-CSRF-Token`. The old password is checked server-side; the new one follows the same policy as
`createsuperuser`. A successful change returns **204** and revokes other sessions on that account.

Only superusers may manage other accounts:

| Method & path | Body / headers | Response |
|---|---|---|
| `GET /users` | session | `{"results":[{id,username,is_active,is_staff,is_superuser,created_at,grants: [{model,action}]}]}` |
| `POST /users` | `{username,password}` + CSRF | **201**, staff account (may sign in to `/admin/`) with no grants |
| `GET /users/{id}` | session | account + current `ETag`; **404** when missing |
| `PUT /users/{id}` | `{is_active,grants:[{model,action}]}` + CSRF + `If-Match` | **200** + new `ETag`; replaces grants atomically, rejects unknown model/action |
| `PUT /users/{id}/password` | `{new_password}` + CSRF + `If-Match` | **204**, revokes the target's sessions |

Account changes require a single strong `If-Match` (**428** if absent, **412** if stale). You cannot deactivate
your own account. Passwords never appear in account responses or audit details. Account mutations and their audit
entries share a transaction; login/logout and CLI changes are still logged best-effort.

## Password resets

Single-use recovery tokens (M4-07). A token is a 256-bit secret presented as `cr_…`; only its SHA-256 is stored, it
expires one hour after issuance (server-fixed), and it is redeemed exactly once.

| Method & path | Body / headers | Response |
|---|---|---|
| `POST /password-resets` | `{"username"}` + CSRF, superuser session | **201** `{"id","token","user_id","username","created_at","expires_at"}` — the plaintext exists exactly once, here; **400** for an unknown or inactive owner (one generic body either way); **429** + `Retry-After` when rate-limited |
| `POST /reset-password` | `{"token","new_password"}` — public: no session, no CSRF, no `If-Match` | **204**; one generic **400** for invalid, expired, already-used and forged tokens (not an account-existence oracle); **429** + `Retry-After` when rate-limited; **403** on a cross-origin `Origin` |

Issuance supersedes the account's outstanding tokens. The exchange checks the new password against the same policy as
`createsuperuser` **before** consuming the token (a rejected password does not burn it), then replaces the password and
destroys every session of the account — in the same transaction as the `password_reset` audit row (detail
`{"via":"reset_token"}` distinguishes it from a superuser's direct reset). The exchange deliberately does not check
`is_active`: a token issued while the account was active stays redeemable after deactivation (the account still cannot
sign in). The token is not emailed: accounts have no email address.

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
| `PATCH /models/{slug}/records/bulk` | change | body: `{items:[{id,etag}],changes:{…}}` | `200 {updated,results}`; atomic partial update of 1–100 records |
| `DELETE /models/{slug}/records/bulk` | delete | body: `{items:[{id,etag}]}` | `200 {deleted}`; atomic deletion of 1–100 records |

Each bulk item carries the quoted strong ETag returned by its current record response. IDs must be unique. Permission,
validation, conditional SQL and an audit row run for every target inside one transaction; any missing, stale, invalid or
undeletable target rolls back the entire request. The admin UI refreshes selected rows before showing its update/delete
confirmation. Bulk update changes only one UI-selected field, while direct API clients may submit any normal allowlisted
PATCH body. Bulk requests also require the normal session cookie and CSRF token.

A bulk update contains an `items` array and one shared `changes` object. Each `etag` string contains the complete quoted ETag
header returned for that record. The response includes every resulting full record and the number whose values changed. A
no-op target remains in `results` but does not increment `updated` or create an audit row. Bulk delete uses only `items` and
returns the committed deletion count.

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

## Audit log (superusers only)

`GET /audit?page=&per_page=` → `{"results":[{id, at, username, event, model, record_id, detail}], total, page, per_page}`,
newest first. Any other parameter is **400**; non-superusers get **403**.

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
| 400 | `bad_request` | malformed JSON, bad query parameter, bad `If-Match` syntax |
| 401 | `unauthorized` | no/invalid/expired session; failed login |
| 403 | `forbidden` | CSRF or Origin failure; lacking permission on a viewable model; audit log as non-superuser |
| 404 | `not_found` | unknown route, slug, id, or a model the caller cannot see |
| 412 | `precondition_failed` | `If-Match` does not match the current record |
| 413 | `payload_too_large` | body over 1 MiB |
| 415 | `unsupported_media_type` | missing `Content-Type: application/json` |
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
