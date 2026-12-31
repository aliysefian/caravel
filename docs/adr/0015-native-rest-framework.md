# ADR-0015: A native REST framework (`caravel-rest`)

**Status:** Accepted

## Context
Applications need a JSON API for their own clients, not only the admin's metadata-driven one. The goal is a Django REST
framework–inspired layer that stays native Rust, on the stack already in the workspace (Tokio, Axum, Tower, SeaORM, Serde),
with OpenAPI generated from the same registrations that create the routes, and without weakening anything the admin enforces
(sessions, CSRF, per-model grants, optimistic concurrency, audit). `AGENTS.md` fixed the framework at seven crates and
requires an ADR and approval for another; the requester asked for exactly one more.

## Decision

### One new crate: `caravel-rest` (the eighth)
```
caravel-rest → core, http, orm            (axum, utoipa, utoipa-axum, utoipa-swagger-ui)
caravel-admin → core, http                (unchanged; now also *implements* the contracts below)
```
It does **not** depend on `caravel-admin`. Everything REST needs from the admin crosses a trait boundary that lives in
`caravel-http` (`security.rs`):

| Contract | Meaning | Implemented by |
|---|---|---|
| `Principal` | id, username, superuser flag, `(resource, action)` grants as plain strings | built by the admin from its permission rows |
| `Authenticator` | `authenticate(&Parts) -> Result<Option<Principal>, ApiError>`; must itself enforce CSRF/`Origin` for unsafe cookie-authenticated requests | `AdminSite::authenticator()` (same session lookup, idle/absolute expiry, active-user check and per-request grant loading as `Authed`) |
| `AuditSink` | append an audit entry | `AdminSite::audit_sink()` (writes `admin_audit_log`) |

So REST callers are the admin's users, REST authorization is the admin's grants (`view`/`add`/`change`/`delete` on a model
slug), and REST writes show up in the admin's audit log. `Authed` and `SessionAuthenticator` share one function.
`caravel-orm` is a dependency because model metadata (`AdminModel::META`, `column_by_name`, `to_record`) is shared with the
admin: the allowlists for filtering, ordering and search start from the same `filterable`/`sortable`/`searchable` flags, and
ETags are byte-identical to the admin's (a REST `ETag` is valid in an admin `If-Match` and vice versa; tested).

### Explicit DTOs, never models
`ModelResource` names a model and **four DTO types** (`Create`, `Update`, `Patch`, `Response`) and requires explicit mapping
functions (`create`, `update`, `patch`, `to_response`). There is no `ModelSerializer`. Mass assignment is blocked twice:
the mapping functions only touch fields the developer wrote, and every request body is checked against the DTO's own OpenAPI
schema, so an undeclared or `read_only` property is a field-level 422 (not silently ignored). If the writable set cannot be
derived from the schema (flatten, `oneOf`), the endpoint fails closed (500 + log) rather than guessing. `Patch<T>` models
absent / `null` / value for PATCH.

### Validation: plain code over the existing `ValidationErrors`
The task suggested Garde or Validator. The repository has neither: `caravel-core` already owns `ValidationErrors` (field-keyed,
`__all__` for non-field) and the admin's `validate_payload`. A second validation framework would be a competing system, so
DTOs implement `Validate` (a one-method trait over the same `ValidationErrors`) with small helpers (`validate::check`).
Garde remains compatible: a `Validate` impl can convert a `garde::Report` in a few lines. *Trade-off:* no derive-based rules;
that is deliberate until a second use proves the need.

### One registration mechanism for routes and documentation
Every endpoint is a `utoipa_axum::router::UtoipaMethodRouter`: `(schemas, Paths, MethodRouter)`. Function-based views produce
one with `routes!(handler)` (`#[utoipa::path]` is the documentation); ViewSets and custom actions build the same tuple from
their configuration. `RestRouter::build` rejects route conflicts (method + path, parameter names ignored, checked after
nesting/prefixing/trailing-slash normalization) and duplicate operation ids, mounts everything under `prefix[/version]`, and
derives the OpenAPI document from the same values. There is no second registry. Operations are assembled as JSON and parsed into
`utoipa`'s typed `Operation`, so a malformed one fails at build time and builder method names do not couple us to a `utoipa`
minor version.

### Security defaults
* **Deny by default.** A `ModelResource`'s default policy is `ModelPermissions`: the admin's grants for reads *and* writes (a
  custom action declares which grant it needs). `AllowAny` must be written out. The four requested policies exist
  (`AllowAny`, `IsAuthenticated`, `IsAdmin`, `IsAdminOrReadOnly`).
* Policies run **before** any body is parsed or row is read; anonymous + denied → 401, authenticated + denied → 403.
  `scope` (query scoping) is applied before filtering, counting and pagination and before every single-object lookup
  (out of scope → 404); `object_permission` guards single-object operations (→ 403).
* Writes to existing objects require `If-Match` (428 otherwise; `IfMatch::Optional` is opt-in). The write is conditional in SQL
  (`WHERE <every column unchanged>`), so a concurrent change is a 412, not a lost update.
* CSRF: the authenticator enforces the `X-CSRF-Token` and `Origin` rules for every unsafe method sent with a session cookie.
  No bearer-token authentication exists in Caravel, so none is offered; the `Authenticator` trait is the extension point.
* Errors are RFC 9457 Problem Details (`application/problem+json`, `urn:caravel:problem:<code>`); internal errors carry no detail.
* Client-named things (filter fields/operators, ordering, search) pass allowlists first and are bound as SQL parameters; LIKE
  wildcards are escaped. Page size is capped; page arithmetic cannot overflow.

### The session cookie must reach the API
The admin cookie is `Path=/admin`. A REST API at `/api/v1` would never receive it. `AdminConfig::session_cookie_path` (default
`/admin`, unchanged) lets an application widen it; the blog example sets `/`. Cost: the cookie is now sent to every route of the
application (still `HttpOnly`, `SameSite=Lax` since ADR-0029, `Secure` when configured; CSRF is enforced on the REST routes by the same
authenticator). This is the one place where adding REST changes an admin-visible attribute, and it is opt-in per application.

### Docs
`/docs` (embedded Swagger UI, vendored assets, no CDN) and `/openapi.json`, both paths configurable. The document is protected by
`DocsAccess::{Public, Authenticated (default), Admin}`; the UI page is static and served whenever docs are enabled;
`DocsConfig::disabled()` removes both (404). Only the docs subtree gets `style-src 'unsafe-inline'`, as in ADR-0014.

### Out of scope here
Bearer/API-key/OAuth authentication, CORS, per-endpoint rate limiting, limit/offset and cursor pagination (the `Pagination`
trait is the extension point), nested/related-object serializers, bulk operations, content negotiation beyond JSON. See
`docs/known-issues.md`.

## Alternatives considered
* **Make `caravel-admin` export the extractor and have REST depend on it** — rejected (the requirement, and it would drag the
  embedded UI and its build step into API-only deployments).
* **A separate `caravel-auth` crate** — would be a ninth crate; the trait boundary in `caravel-http` achieves the sharing without
  it and keeps account storage where it already is. Revisit if non-admin accounts arrive.
* **`ModelSerializer`-style derive** — rejected for now; see ADR-0016.
* **`aide` / hand-written OpenAPI only** — `utoipa` was already in the tree (Swagger UI) and `utoipa-axum` gives the shared
  registration tuple.

## Evidence
`crates/caravel-rest/tests/` (viewset, listing, routing, openapi) against a real database, and `examples/blog/tests/rest.rs`
through the admin's real sessions, on SQLite and PostgreSQL 17: CRUD, 401/403/404 matrix, grants-per-verb, scoping before
counts, object-level permission, PATCH missing/null/value, mass-assignment refusal, `If-Match` 428/412, CSRF/Origin, audit
entries, SQL-injection and LIKE-wildcard regressions, pagination bounds, route conflicts, trailing slash, versioning, docs access
modes, OpenAPI 3.1 validity (`oas3`), every documented operation is routed (and undocumented verbs are not), query count per
request constant (no N+1). The PostgreSQL run found two real problems, both fixed and covered: sqlx's per-connection prepared
statement cache fails when the same SQL text is bound with different integer widths (REST bound `int4`, the admin `int8`; and
SeaORM's no-op update re-selects with `int4`), which also made an **empty admin PATCH return 500 on PostgreSQL** (pre-existing).
Playwright: Swagger UI at `/docs/` loads under the CSP with no external requests, a write without the CSRF token is refused (403)
and succeeds (201) after authorizing it in the UI.
