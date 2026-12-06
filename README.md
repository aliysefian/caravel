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
* `check_schema::<M>()` test helper: model metadata vs. the real SQLite table
* **SQLite and PostgreSQL** (chosen from the URL; tested on PostgreSQL 17), explicit migrations (`migrate`), CLI: `new`, `migrate`, `runserver`, `createsuperuser`, `createuser`, `grant`, `revoke`, `permissions`, `worker`
* CI on GitHub (SQLite and PostgreSQL legs), benchmark harness (no published results)

The full list, with the test that backs each line, is in [docs/features.md](docs/features.md).

**Not implemented** (proposed only; see [docs/roadmap.md](docs/roadmap.md)): `makemigrations`/schema diffing,
relations, MySQL, TLS to Redis, user/permission management UI, password reset/MFA, plugin system, templates/forms
outside the admin, publication to crates.io. Read [docs/security.md](docs/security.md) and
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

# Optional: a restricted account that may only view posts
target/release/blog createuser --username reader
target/release/blog grant --username reader --model posts --actions view
```

The binary is self-contained: copy `target/release/blog` anywhere without Node.js.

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
| `crates/caravel-admin` | Registry (`AdminSite`), JSON API, auth/sessions, embedded UI (`frontend/`). |
| `crates/caravel-tasks` | Background jobs: thin glue over apalis, `worker`, built-in maintenance jobs. |
| `crates/caravel-cli` | Project-side command runner and the `caravel` tool. |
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
cargo test -p caravel-cli --test scaffold_e2e -- --ignored         # `caravel new` → compile → migrate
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
| [API](docs/api.md) · [CLI](docs/cli.md) · [Models](docs/models.md) | references |
| [Architecture](docs/architecture.md) · [ADRs](docs/adr/README.md) | how and why |
| [Security](docs/security.md) · [Known issues](docs/known-issues.md) · [Roadmap](docs/roadmap.md) | the honest parts |
| [Blog example](docs/blog-example.md) · [Benchmarks](bench/README.md) | examples and measurement |
| [CONTRIBUTING](CONTRIBUTING.md) · [SECURITY](SECURITY.md) · [CHANGELOG](CHANGELOG.md) · [AGENTS](AGENTS.md) | project |

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. "Django" is a registered
trademark of the Django Software Foundation; Caravel is an independent project inspired by its design and is not
affiliated with or endorsed by the DSF.
