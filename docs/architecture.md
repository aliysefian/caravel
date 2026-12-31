# Architecture

Status legend: everything here is **implemented** unless marked *(proposed)*.

## Crates

```
                    ┌────────────────┐
                    │ caravel-cli   │  run::<Project>(), `caravel` tool
                    └───────┬────────┘
              ┌─────────────┼───────────────┐
              ▼             ▼               ▼
      caravel-admin   caravel-http   caravel-orm ──► caravel-macros (syn/quote)
        │      │            │               │
        │      └────────────┼───────────────┤
        ▼                   ▼               ▼
                       caravel-core  (serde, thiserror, async-trait)
```
(`admin` uses `orm` only in its tests; at runtime it sees models solely through `core::ModelAdapter`. A seventh crate,
`caravel-tasks` (apalis-based background jobs, [ADR-0013](/caravel/design/adr-records/0013-background-tasks-with-apalis/)),
sits between `admin` and `cli`. An eighth, **`caravel-rest`** ([ADR-0015](adr/0015-native-rest-framework.md)), depends on `core`, `http` and `orm` —
**never on `admin`**: it reaches accounts, sessions, grants and the audit log through the `Authenticator` / `AuditSink` traits in
`caravel-http`, which `admin` implements (`AdminSite::authenticator()`, `::audit_sink()`). A ninth, **`caravel-auth`**
([ADR-0021](adr/0021-auth-crate.md)), owns identity — accounts, sessions, grants, groups, bearer tokens (M4-04) and
the optional second factor (M4-06) — and depends only downward
(`core`, `http`, `orm`); `admin` consumes it, `rest` depends on neither. A tenth, **`caravel-web`** ([ADR-0024](adr/0024-templates-and-forms.md)),
renders HTML pages and forms outside the admin; it depends on `core` and `http` and learns the caller through `Authenticator`, and signs people in and out
through `Accounts` ([ADR-0029](adr/0029-accounts-on-public-pages.md)), both implemented by `admin`. The application (e.g. `examples/blog`) wires the two together.)
Rationale: [ADR-0001](adr/0001-workspace-and-crate-boundaries.md), [ADR-0021](adr/0021-auth-crate.md).

## One model, end to end

1. **Declaration** — a SeaORM `Model` with `#[derive(DeriveEntityModel, AdminModel)]`.
2. **Compile time** — `AdminModel` emits `impl caravel_orm::AdminModel`: static `ModelMeta` (fields, kinds, limits,
   editable/sortable/filterable/searchable flags), `to_record`, `column_by_name`, `pk_column`, `apply`.
3. **Startup** — the application builds an `AdminSite`, registering `SeaAdapter::<Model>::new(db)` (typed inside,
   `dyn ModelAdapter` outside).
4. **Request** — `Authed` extractor (session + active user + CSRF/Origin + loaded permissions) → handler resolves the slug
   in the registry *and checks the per-model permission* → `ModelAdapter` method; writes also carry `If-Match` and are
   followed by an audit entry.
5. **Write path** — `validate_payload(meta, json)` (types, lengths, blank/null, unknown & read-only fields rejected) →
   `M::apply` (typed `ActiveValue::Set`) → SeaORM insert/update (parameterised SQL).
6. **Read path** — `ListQuery::validate` (page bounds, sort/filter allowlists, typed filter values) → SeaQuery with
   bound parameters; search is `LIKE … ESCAPE '\'` over `searchable` fields; stable ordering with PK tie-break.
7. **UI** — `GET /admin/api/models` returns the metadata; the React app renders tables and forms from it.

## HTTP surface

| Method & path | Purpose |
|---|---|
| `POST /admin/api/login`, `POST /admin/api/logout`, `GET /admin/api/session` | auth |
| `GET /admin/api/models`, `GET /admin/api/models/{slug}` | discovery, metadata |
| `GET /admin/api/audit` | audit log (superusers; `page`, `per_page`) |
| `GET /admin/api/openapi.json`, `GET /admin/api/docs/` | OpenAPI document (per user, needs a session) and Swagger UI |
| `GET/POST /admin/api/models/{slug}/records` | list (`page`, `per_page`≤100, `sort=[-]field`, `q`, `filter.<field>`), create |
| `GET/PUT/PATCH/DELETE /admin/api/models/{slug}/records/{id}` | retrieve (with `ETag`), replace, partial update, delete — the last three require `If-Match` |
| `PATCH/DELETE /admin/api/models/{slug}/records/bulk` | atomic update/delete of 1–100 targets, each with its own ETag and audit row |
| `GET/PATCH/DELETE /admin/api/models/{slug}/records/bulk/matching` | count, or atomically update/delete, all (at most 100) records matching the list's filters; one ETag for the set |
| `GET /admin`, `/admin/`, `/admin/{*path}` | embedded UI (SPA fallback) |

Errors: `{"error":{"code","message","fields?"}}` — 400 bad request, 401, 403 (CSRF/Origin), 404, 413, 415,
412 stale `If-Match`, 422 validation (`fields` keyed by field name, `__all__` for non-field), 428 missing `If-Match`, 429 (`Retry-After`), 500 (generic).

## The REST request path (`caravel-rest`)

```
request ─► base layers (trace, body limit 1 MiB, 30 s timeout, security headers)
        ─► Axum route from RestRouter (the same UtoipaMethodRouter that produced the OpenAPI operation)
        ─► `Caller` extractor ── Authenticator (admin session lookup, active user, grants, CSRF/Origin on unsafe methods)
        ─► policy check (`ModelResource::permission`)           401 anonymous / 403 authenticated
        ─► scope → object lookup → object_permission → If-Match  404 / 403 / 428 / 412
        ─► body: JSON → writable-field check (from the DTO schema) → serde → `Validate`    415 / 413 / 400 / 422
        ─► explicit DTO→ActiveModel mapping → hook → conditional SQL write → audit (AuditSink)
        ─► explicit model→Response DTO, ETag header          errors anywhere: RFC 9457 Problem Details
```
Startup (`RestRouter::build`): collect endpoints → normalize trailing slashes → reject duplicate (method, path) and operation ids →
nest under `/{prefix}/{version}` with Problem fallbacks inside that prefix → assemble the OpenAPI 3.1 document from the same endpoints → mount
Swagger UI/`/openapi.json` → wrap with the base layers. Guide: [rest-framework.md](rest-framework.md).

| Method & path (blog example) | Purpose |
|---|---|
| `GET/POST /api/v1/posts` | list (page, page_size, ordering, search, filters), create |
| `GET/PUT/PATCH/DELETE /api/v1/posts/{id}` | retrieve (ETag), replace, partial update, delete (`If-Match`) |
| `PATCH/DELETE /api/v1/posts/bulk` | generated ViewSet bulk update/delete; scoped, object-checked, conditional and audited per row |
| `POST /api/v1/posts/{id}/publish` | custom action |
| `GET /api/v1/blog/summary` | function-based view in a nested router |
| `GET /openapi.json`, `GET /docs/` | OpenAPI 3.1 document (policy-protected) and embedded Swagger UI |

## Frontend

`crates/caravel-admin/frontend`: Vite + React + TypeScript + Tailwind + shadcn/ui. TanStack Query owns server state;
TanStack Table renders columns derived from metadata; sorting, paging, search and filtering are server-side.
Forms are generated per field kind; server validation errors map to fields with `aria-invalid`/`aria-describedby`.

## Data

SQLite or PostgreSQL, chosen from the URL. Tables: `blog_posts` (example), `admin_users`, `admin_sessions`, `admin_permissions`, `admin_audit_log`, `seaql_migrations`. File databases use WAL.

## Not yet designed *(proposed)*

Richer field types, other database backends, and permission/user management UI.
Integer foreign-key selectors, Redis-shared login limits, background jobs, and the native REST layer are implemented;
see the [feature matrix](features.md) and [roadmap](roadmap.md) for their current limits.
