# Caravel

A Django-inspired, **native Rust** web framework — pre-alpha, one vertical slice.

Declare a model once; get database persistence, compile-time metadata, server-side validation, CRUD, and an
embedded React administration UI generated from that metadata. No Python, no Node.js at runtime.

```rust
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "blog_posts")]
#[admin(name = "Post", slug = "posts")]
pub struct Model {
    #[sea_orm(primary_key)] pub id: i32,
    #[admin(max_length = 200, searchable)] pub title: String,
    #[admin(text)] pub content: String,
    #[admin(filterable)] pub published: bool,
}
```

## Status: what exists and what doesn't

**Implemented and tested** (see [Testing](#testing)):

* `#[derive(AdminModel)]` composed with SeaORM's `DeriveEntityModel` (ADR-0003), typed CRUD adapter, explicit registry
* Dynamic admin JSON API: discovery, metadata, list + pagination + allowlisted sort/filter/search, create, get,
  replace/patch, delete, structured validation errors
* Embedded, metadata-driven React UI (shadcn/ui, TanStack Query/Table): login, model navigation, searchable sortable
  paginated tables, dynamic create/edit forms, delete confirmation, loading/empty/error states, responsive layout
* Administrator auth: Argon2id, server-side sessions, CSRF, login rate limiting, no default credentials
* Per-model permissions (`view/add/change/delete`), superusers, and an audit log (UI + API, superusers only)
* Optimistic concurrency: ETag on reads, mandatory `If-Match` on update/delete, atomic conditional writes, conflict UX
* **OpenAPI 3.0 + Swagger UI** generated from model metadata (per user), embedded in the binary
* **Redis**-shared login rate limits across instances, and **background jobs** ([apalis](https://docs.rs/apalis)) with a `worker` command, built-in session purge and opt-in audit-log retention
* Rich model fields (dates/times, decimals, enums, UUID primary keys and JSON), explicit foreign-key metadata,
  one-to-one uniqueness and many-to-many junction models; declarative ranges/regex, custom field validators and
  model clean hooks shared by generated admin and REST writes; permission-aware related-record selectors in the admin
* `check_schema::<M>()` test helper: model metadata and declared relations vs. real SQLite or PostgreSQL tables
* **Native REST framework** (`caravel-rest`, [guide](docs/rest-framework.md)): typed create/update/patch/response DTOs, function-based views, generic views,
  a `ModelViewSet`-style `ViewSet`, custom actions, `RestRouter` (prefix, version, nesting, conflict detection) generating routes **and** OpenAPI 3.1 from
  one registration, pluggable pagination with allowlisted filter/order/search and related expansion, RFC 9457 Problem Details, the admin's sessions/grants/audit/ETags,
  embedded Swagger UI at `/docs` (no CDN, no Node)
* **HTML pages and forms** (`caravel-web`, [guide](docs/web.md)): embedded, autoescaped MiniJinja templates, static files under content-hashed names, hand-written typed forms with the
  session's CSRF token, field errors and re-display; the blog has a public index, post pages and a comment form;
  ready-made logic for sign-in, sign-out and password recovery by email on your own pages
* **Files and images** ([guide](docs/media.md)): upload fields in the admin and REST with a file picker in Swagger UI, checked by content and
  size, kept in a media directory or your own storage; optional **two-factor login** for accounts
* **SQLite and PostgreSQL** (chosen from the URL; tested on PostgreSQL 16, 17 and 18), explicit migrations (`migrate`) and
  reviewable migration-file generation (`makemigrations`), CLI: `new`, `startapp`, `makemigrations`, `migrate`,
  `runserver`, `createsuperuser`, `createuser`, `grant`, `revoke`, `permissions`, `worker`, `openapi export`
* CI on GitHub (SQLite and PostgreSQL legs), benchmark harness with [measured results](bench/README.md)

The full list, with the test that backs each line, is in [docs/features.md](docs/features.md).

**Not implemented** (proposed or deliberately deferred; see [docs/roadmap.md](docs/roadmap.md) and the task list in
[docs/tasks.md](docs/tasks.md)): MySQL, translations,
permissions per field, a plugin system, and publication to crates.io.
DTO/ViewSet derive macros are rejected for now by ADR-0016. Read [docs/security.md](docs/security.md) and
[docs/known-issues.md](docs/known-issues.md) before exposing anything.

**Website and tutorial:** <https://aliysefian.github.io/caravel/> (Astro Starlight, published by the *Website* workflow; sources in [`docs-site/`](docs-site/), guides and reference are synced from [`docs/`](docs/)).

## Quick start

Requirements: Rust (stable, tested on 1.100.1), Node.js ≥ 22 (build time only). PostgreSQL and Redis are optional; see [production setup](docs/production.md).

```bash
# 1. Build the admin UI (embedded into the binary at compile time)
(cd crates/caravel-admin/frontend && npm ci && npm run build)

# 2. Build and run the example blog
cargo build --release -p blog
export DATABASE_URL="sqlite://blog.sqlite3?mode=rwc"
target/release/blog migrate
target/release/blog createsuperuser --username admin     # prompts for a password (>= 12 chars)
target/release/blog runserver                            # http://127.0.0.1:8000/admin/

# Optional: a restricted account that may only view posts (--staff: it may sign in to the admin)
target/release/blog createuser --username reader --staff
target/release/blog grant --username reader --model posts --actions view
```

The binary is self-contained: copy `target/release/blog` anywhere without Node.js.

The blog also serves a REST API (`/api/v1/posts`, Swagger UI at `/docs/` after signing in to the admin, OpenAPI at `/openapi.json`):

```bash
curl -s localhost:8000/api/v1/posts                      # anonymous: published posts only
# sign in via POST /admin/api/login (cookie + csrf_token), then use the cookie and X-CSRF-Token for writes; see docs/rest-framework.md
target/release/blog openapi export -o openapi.json       # needs no database
```

Create your own project (framework is not on crates.io yet, so it uses path dependencies):

```bash
cargo run -p caravel-cli -- new mysite --framework-path .
cd mysite && cargo run -- migrate && cargo run -- createsuperuser --username admin && cargo run -- runserver
```

## Repository layout

| Path | Purpose |
|---|---|
| `crates/caravel-core` | Metadata, validation, list-query allowlists, `ModelAdapter` trait. No framework deps. |
| `crates/caravel-macros` | `#[derive(AdminModel)]`. Depends only on syn/quote. |
| `crates/caravel-orm` | `AdminModel` trait, generic `SeaAdapter<M>`, SQLite connection helper. |
| `crates/caravel-http` | `ApiError`, security headers/base layers, rate limiter, serving/bind policy. |
| `crates/caravel-auth` | Identity (ADR-0021): account and session tables, Argon2id passwords, grants, groups, their migrations. |
| `crates/caravel-admin` | Registry (`AdminSite`), JSON API, session/CSRF glue (`Authed`), embedded UI (`frontend/`). Consumes `caravel-auth`. |
| `crates/caravel-tasks` | Background jobs: thin glue over apalis, `worker`, built-in maintenance jobs. |
| `crates/caravel-rest` | REST framework: DTOs, views, ViewSets, `RestRouter`, pagination/filtering, Problem Details, OpenAPI + embedded Swagger UI. Never depends on `caravel-admin`. |
| `crates/caravel-web` | HTML outside the admin (ADR-0024): embedded templates and static files, pages, forms. Depends on `core` and `http` only. |
| `crates/caravel-cli` | Project-side command runner and the `caravel` tool (`new`, `startapp`, `openapi export`, …). |
| `examples/blog` | The vertical slice: `Post` model, migration, wiring, integration tests. |
| `e2e/` | Playwright browser tests. `bench/` benchmark harness. `scripts/smoke.sh` binary smoke test. |
| `docs/` | Architecture, ADRs, security, known issues, roadmap. |

## Testing

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked                                     # unit, trybuild, integration, asset tests (SQLite)
# the same suite on PostgreSQL + Redis (see docs/development.md for starting them):
CARAVEL_TEST_DATABASE_URL=postgres://caravel:caravel@127.0.0.1:15432/caravel \
CARAVEL_TEST_REDIS_URL=redis://127.0.0.1:16379/0 cargo test --workspace --locked
cargo test -p caravel-cli --test scaffold_e2e -- --ignored         # `caravel new` + `startapp` → compile → migrate → serve REST (needs curl)
(cd crates/caravel-admin/frontend && npm run lint && npx tsc -b)   # frontend lint + typecheck
scripts/smoke.sh target/release/blog                                # release binary, no Node on PATH
(cd e2e && npm ci && npx playwright install chromium && npx playwright test)   # needs target/release/blog
```

All database tests use real SQLite files (`tempfile`), not mocks. Details and the current result summary are in
[docs/development.md](docs/development.md). CI: [.github/workflows/ci.yml](.github/workflows/ci.yml).

## Documentation

Start at [docs/README.md](docs/README.md). Most-wanted pages:

| | |
|---|---|
| [Feature matrix](docs/features.md) | what is done, partial, planned — with the test behind each item |
| [Requirements](docs/requirements.md) · [Configuration](docs/configuration.md) · [Deployment](docs/deployment.md) | running it |
| [API](docs/api.md) · [CLI](docs/cli.md) · [Models](docs/models.md) · [Migrations](docs/migrations.md) | references and workflows |
| [REST framework](docs/rest-framework.md) · [auth & permissions](docs/rest-security.md) · [OpenAPI & Swagger](docs/rest-openapi.md) · [error reference](docs/rest-errors.md) | the REST API |
| [Architecture](docs/architecture.md) · [ADRs](docs/adr/README.md) | how and why |
| [Security](docs/security.md) · [Known issues](docs/known-issues.md) · [Roadmap](docs/roadmap.md) · [Tasks](docs/tasks.md) | the honest parts |
| [Blog example](docs/blog-example.md) · [Benchmarks](bench/README.md) | examples and measurement |
| [CONTRIBUTING](CONTRIBUTING.md) · [SECURITY](SECURITY.md) · [CHANGELOG](CHANGELOG.md) · [AGENTS](AGENTS.md) | project |

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. "Django" is a registered
trademark of the Django Software Foundation; Caravel is an independent project inspired by its design and is not
affiliated with or endorsed by the DSF.
