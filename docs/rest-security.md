# REST authentication and permissions

## Who is the caller?

REST authenticates with **the admin's accounts and sessions**: the `caravel_admin_session` cookie, looked up server-side
(only a SHA-256 of the token is stored), with idle and absolute expiry, inactive users rejected on the next request, and the
user's grants loaded from the database on every request (a revoked grant applies immediately). This is the same code the admin
API uses; `caravel-rest` sees it only through the `caravel_http::Authenticator` trait
(`AdminSite::authenticator()`).

| Situation | Result |
|---|---|
| no session cookie | anonymous (`Caller(None)`): allowed only where the policy says so |
| cookie present but expired/unknown/user inactive | **401**, even on a public endpoint |
| unsafe method (`POST PUT PATCH DELETE`) with a session | `X-CSRF-Token` must equal the session's token, else **403**; an `Origin` header, if present, must match `Host` or `trusted_origins`, else **403** |
| safe method (`GET HEAD`) | no CSRF token needed |

Bearer tokens/API keys are **not** implemented, and no placeholder is offered: implement `Authenticator` yourself if you need one.

### The session cookie path
The admin sets `Path=/admin`, so a browser would never send it to `/api/v1`. To use REST from a browser with the admin session, set
`AdminConfig::session_cookie_path` to a prefix that covers both (the blog uses `/`). That is an opt-in widening: the cookie
(`HttpOnly`, `SameSite=Strict`, `Secure` behind a TLS proxy) is then sent on every route of the application, and CSRF protection
for those routes comes from the authenticator, not from path scoping. Non-browser clients do not care about cookie paths.

## Permission policies

A policy decides **before the body is parsed and before any row is read**. Denied + anonymous → 401; denied + authenticated → 403.

| Policy | Allows |
|---|---|
| `ModelPermissions` | **default.** `view` for list/retrieve/safe actions, `add` for create, `change` for update/patch, `delete` for destroy, the declared grant for a custom action — the same grants as the admin (`caravel grant …`); superusers pass |
| `AllowAny` | everyone, anonymous included. Must be chosen explicitly |
| `IsAuthenticated` | any signed-in active user |
| `IsAdmin` | superusers |
| `IsAdminOrReadOnly` | safe operations for everyone; everything else for superusers |
| `All(vec![...])` | every listed policy |

Write your own by implementing `Permission { allows(&Access) -> bool; describe() -> String }` (see the blog's
`PublicReadGrantedWrite`). The policy's `describe()` is shown in the operation's OpenAPI description, and the operation's
`security` requirement is derived from the same object (anonymous access is documented only where the policy actually allows it).
**Generated write endpoints are closed by default**: until a user is granted `add`/`change`/`delete` on the model, every write is a 403.

## Object-level permissions and query scoping

* `ModelResource::scope(caller, select)` restricts which rows exist for this caller. It runs before filtering, counting and
  pagination (so `count` and `total_pages` cannot leak hidden rows) and before every single-object lookup; an out-of-scope
  object is a **404**, not a 403, so its existence is not revealed.
* `ModelResource::object_permission(caller, op, model)` guards one in-scope object for retrieve/update/patch/destroy and custom
  detail actions (false → **403**). It is not applied to lists; use `scope` for that.
* `ModelResource::row_policy()` may return the same `RowPolicy` the admin adapter uses (ADR-0020). Its `on_create` hook then
  runs on every create, after `before_create` and before model validation: it can derive editable values from the caller
  (for example the owner) or reject the request with field errors (**422**). Superusers bypass it. It does not replace `scope`.

## Writes, concurrency and audit

* Updates, patches, deletes and state-changing detail actions need `If-Match: "<etag>"` (428 if absent, 412 if stale; `*` and lists
  are refused). The ETag is the admin's (`etag(model.to_record())`), so tags are interchangeable between the two APIs. The write is
  `UPDATE … WHERE id = ? AND <every column still equals what was read>`: a concurrent change is a 412, never a lost update.
* ViewSet create/update/delete and actions that call `ActionCall::save` write through `AuditSink::record_in_transaction`
  (the admin's `admin_audit_log`). The row and audit entry commit together; audit failure rolls back the mutation.
  `detail` carries `{"via": "rest", …}` and a field diff; long strings are clipped; no tokens or passwords are logged.
  Custom actions writing SQL directly must explicitly manage their own transaction and audit row.

## What is not protected

Per-endpoint rate limits and explicit-origin CORS are opt-in. The session cookie stays `SameSite=Strict`, so CORS alone
does not enable cross-site browser credentials. Request size/time limits come from the base layers (1 MiB body is refused
with 413; see `caravel_http::BODY_LIMIT_BYTES`).
