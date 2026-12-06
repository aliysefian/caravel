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
sits between `admin` and `cli`.)
Rationale: [ADR-0001](adr/0001-workspace-and-crate-boundaries.md).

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
| `GET /admin`, `/admin/`, `/admin/{*path}` | embedded UI (SPA fallback) |

Errors: `{"error":{"code","message","fields?"}}` — 400 bad request, 401, 403 (CSRF/Origin), 404, 413, 415,
412 stale `If-Match`, 422 validation (`fields` keyed by field name, `__all__` for non-field), 428 missing `If-Match`, 429 (`Retry-After`), 500 (generic).

## Frontend

`crates/caravel-admin/frontend`: Vite + React + TypeScript + Tailwind + shadcn/ui. TanStack Query owns server state;
TanStack Table renders columns derived from metadata; sorting, paging, search and filtering are server-side.
Forms are generated per field kind; server validation errors map to fields with `aria-invalid`/`aria-describedby`.

## Data

SQLite or PostgreSQL, chosen from the URL. Tables: `blog_posts` (example), `admin_users`, `admin_sessions`, `admin_permissions`, `admin_audit_log`, `seaql_migrations`. File databases use WAL.

## Not yet designed *(proposed)*

Relations/foreign keys in the admin, other databases, permission/user management UI, multi-instance rate limiting and session
stores, background jobs, a non-admin application layer.
