# Development setup

## Toolchains

* Rust 1.98 or newer via rustup (`rust-toolchain.toml` requests rustfmt + clippy). The workspace checks on 1.98;
  CI runs the SQLite suite on that version and both database suites on stable.
* Node.js ≥ 22 (`.nvmrc` says 26) — **build and test time only**.
* `sqlite3` CLI (seed script), `curl` (smoke test). Benchmarks additionally need `oha`, `taskset`, Python 3.

## Reproducible build

```bash
(cd crates/caravel-admin/frontend && npm ci && npm run build)   # -> frontend/dist (gitignored)
cargo build --release --locked -p blog
```

`Cargo.lock` and both `package-lock.json` files are committed; CI uses `--locked` and `npm ci`. A release build fails
loudly if `frontend/dist/index.html` is missing (ADR-0007).

## Frontend iteration

```bash
cargo run -p blog -- runserver &          # API on :8000
cd crates/caravel-admin/frontend && npm run dev   # Vite dev server proxies /admin/api to :8000
```
After changing the UI, run `npm run build` and rebuild the Rust crate before testing the embedded copy.

## Documentation site and tutorial

`docs-site/` is an [Astro Starlight](https://starlight.astro.build/) site, deployed to GitHub Pages by the `Website`
workflow (one-time setup: *Settings → Pages → Source: GitHub Actions*). The tutorial pages are MDX files committed in
`docs-site/src/content/docs/tutorial/`. Everything else (guides, reference, design, project pages) is **copied at build
time from `docs/`, `CHANGELOG.md`, `CONTRIBUTING.md` and `bench/README.md`** by `scripts/sync-docs.mjs`, which also rewrites
links; edit the sources, never the generated copies (they are gitignored).

```bash
cd docs-site && npm ci
npm run dev                       # live preview at http://localhost:4321/caravel/
npm run build                     # sync + type-check content + build to dist/
node scripts/check-links.mjs      # every internal link and image must resolve
# regenerate screenshots from a running server (needs the release binaries built):
cd ../e2e && BLOG_BIN=../target/release/blog node tools/screenshots.mjs ../docs-site/src/assets
# the tutorial's own, from the two states of the application it builds:
BEFORE=path/to/part6/mysite AFTER=path/to/part7/mysite node tools/tutorial-screenshots.mjs ../docs-site/src/assets/tutorial
```

Every command and output quoted in the tutorial was run against a generated project. When you change CLI output, error
messages or the scaffold, re-walk the affected tutorial part (the `scaffold_e2e` test covers generation, not the prose).

## PostgreSQL and Redis for the full matrix

```bash
docker run -d --name caravel-test-pg -p 127.0.0.1:15432:5432 \
  -e POSTGRES_USER=caravel -e POSTGRES_PASSWORD=caravel postgres:17-alpine
docker run -d --name caravel-test-redis -p 127.0.0.1:16379:6379 redis:7-alpine

export CARAVEL_TEST_DATABASE_URL=postgres://caravel:caravel@127.0.0.1:15432/caravel
export CARAVEL_TEST_REDIS_URL=redis://127.0.0.1:16379/0
cargo test --workspace --locked          # every test gets its own fresh PostgreSQL database
```

CI treats every warning as an error, in the release build too. To see what it sees, set the same variables:

```bash
export RUSTFLAGS="-D warnings" CARGO_TERM_COLOR=always
cargo build --release --locked -p blog -p caravel-cli
```

Without the two `CARAVEL_TEST_…` variables the suite runs on SQLite and the Redis tests print `SKIPPED`. `scripts/smoke.sh` and the Playwright
run accept `SMOKE_DATABASE_URL` / `SMOKE_REDIS_URL` / `E2E_DATABASE_URL` for the same purpose. Remove the containers with
`docker rm -f caravel-test-pg caravel-test-redis`.

The `rediss://` tests (`tests/redis_tls.rs` and the TLS job test) additionally need `CARAVEL_TEST_REDIS_TLS_URL`, and a
self-signed server certificate is trusted by pointing `SSL_CERT_FILE` at it (the native-certs loader honours that variable
on every platform; nothing in the system trust store is touched). CI starts such a Redis on every leg — the "Start a TLS
Redis" steps in `.github/workflows/ci.yml` are the reference recipe.

## Test data: factories and fixtures

`caravel_orm::testing` helps applications test against a real database. `TestDatabase` gives each test its own database;
`Factory` and `Fixtures` put rows in it. Both work on SQLite and PostgreSQL, with any model that derives `AdminModel`.

**Factories** create valid rows in Rust. The defaults are an ordinary SeaORM `ActiveModel`; each test changes only what it
is about:

```rust
use caravel_orm::testing::{Factory, TestDatabase};

fn posts() -> Factory<post::Model> {
    Factory::new(|n| post::ActiveModel {
        title: Set(format!("Post {n}")),
        content: Set("content".into()),
        published: Set(false),
        ..Default::default()
    })
}

let t = TestDatabase::new().await;
Migrator::up(&t.db, None).await?;
let posts = posts();
let draft = posts.create(&t.db).await?;                                                  // "Post 1"
let live = posts.create_with(&t.db, |p| p.published = Set(true)).await?;                 // "Post 2"
let many = posts.create_many(&t.db, 30, |i, p| p.published = Set(i % 2 == 0)).await?;    // "Post 3" to "Post 32"
```

* `n` counts the rows this factory value has built, from 1. Nothing is random or global, so a test sees the same values
  on every run. Create one factory per model and test: a second one starts at 1 again and may collide on unique columns.
* `create`, `create_with` and `create_many` apply the admin's validation (required fields, field rules, validators,
  uniqueness). For a row that the application would refuse, such as one from before a rule existed, call
  `create_unvalidated`; only the database's own constraints apply then. Read-only fields may be set either way, and row
  policies do not run.
* Related rows are never created for you: create the parent and set the foreign key. Leave a required foreign key out of
  the defaults, and a test that forgets it fails with "This field is required."
* A UUID key that is not set becomes the sequence number (`00000000-0000-0000-0000-000000000001`), not a random value.

**Fixtures** load a reviewable JSON file, for tests and local demo data:

```json
[
  {"model": "authors", "pk": 1, "fields": {"name": "Ada"}},
  {"model": "books", "pk": 1, "fields": {"title": "Notes", "author_id": 1}}
]
```

```rust
let fixtures = Fixtures::new().register::<author::Model>()?.register::<book::Model>()?;
fixtures.load_file(&t.db, concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/library.json")).await?;
```

* `model` is the slug. Only registered models can be loaded. Entries are inserted in file order, so a referenced row
  comes first. `fields` accepts what the admin accepts on create, with the same validation.
* The load is one transaction. An unknown model or field, a wrong type, a missing reference or a violated constraint is an
  error that names the entry (`fixture entry 1 (books): A related record does not exist.`, counted from 0), and nothing
  is stored. The exception is a constraint declared `INITIALLY DEFERRED`: it fails at commit, without an entry.
* `pk` is required, so loading the same file twice fails instead of duplicating or overwriting rows. The PostgreSQL
  sequence is moved past the loaded ids, and ordinary inserts continue after them.
* A file is limited to 1 MiB (`MAX_FIXTURE_BYTES`).
* Accounts, sessions, grants, tokens and the audit log cannot be loaded: their entities are not `AdminModel`s, and
  registering a model of your own that maps to one of those tables (`FRAMEWORK_TABLES`) is an error. Create test accounts
  with `caravel_admin::auth::create_user`.

Both write directly to the database: no audit entry is recorded, and a list total that a running application has already
cached stays stale until it expires. In a test, create the rows before the first list request. The blog uses both:
`examples/blog/tests/common/mod.rs` defines its factories and `examples/blog/tests/fixtures.rs` loads
`tests/data/demo.json`.

## Test suites

| Suite | Command | What it covers |
|---|---|---|
| core/http unit | `cargo test -p caravel-core -p caravel-http` | validation, allowlists, rate limiter, bind policy, tokens |
| macro + ORM | `cargo test -p caravel-orm` | typed CRUD on real SQLite, injection, LIKE escaping, factories and fixtures; trybuild pass/fail |
| admin | `cargo test -p caravel-admin` | embedded asset serving, SPA fallback, traversal, cookie/Origin parsing |
| blog integration | `cargo test -p blog` | migrations (incl. schema-vs-metadata check, superuser backfill), CRUD API, validation, SQLi regression, auth, CSRF, rate limits, sessions, headers, ETag/If-Match concurrency, permissions, audit log, CLI |
| rest | `cargo test -p caravel-rest` | the REST framework against a real database: CRUD, validation, PATCH, mass assignment, auth matrix, scoping, object permissions, If-Match, pagination/filter/order/search, SQL-injection regressions, route conflicts, trailing slash/versioning, actions, OpenAPI validity and consistency, Swagger assets |
| web | `cargo test -p caravel-web` | templates (escaping, undefined variables, nothing leaked by a failed render), forms (CSRF, content types, malformed bodies, re-display), static files (hashes, caching, traversal, SVG), the examples in `docs/web.md`; the disk loaders' absence with `--release` |
| scaffold | `cargo test -p caravel-cli --test scaffold_e2e -- --ignored` | `new` + `startapp`: generated project compiles, passes its own test, migrates, serves REST, the page and `runserver --reload` (needs `curl`) |
| reload | `cargo test -p caravel-cli --test reload` | `runserver --reload` with real processes: compile errors, bursts, signals, no orphans |
| smoke | `scripts/smoke.sh target/release/blog` | release binary with minimal PATH |
| TypeScript client | `cd examples/blog-client && npm ci && npm test` | types generated from the exported OpenAPI document compile, forbidden requests do not, and the client works against `target/release/blog` |
| browser | `cd e2e && npx playwright test` | login, Post create/edit/delete, server validation display, search/filter/sort/pagination, XSS-as-text, mobile drawer, two-session edit/delete conflicts, view-only user, audit log page |

### Last verified run (2026-12-13)

Locally (aarch64 Linux, Rust stable, PostgreSQL 17, Redis 7), with group management (M4-30) and the row-policy create
hook (M4-31): **254 Rust tests pass on SQLite and the same 254 on PostgreSQL** (6 ignored: illustrative doctests and the
scaffold test), nothing skipped; `fmt --check` and `clippy -D warnings` are clean; the scaffold test passes; **28
Playwright tests pass on SQLite and on PostgreSQL** against the release binary; the docs site builds with no broken links.
GitHub CI was green on all seven jobs for the group-management commit.

GitHub Actions did not execute the workflow between 2026-12-09 and 2026-12-13: `ci.yml` was unparsable (an unquoted
`: ` in a step name), which GitHub shows as a zero-job *failure* run. Run `python3 scripts/check-workflows.py` before
pushing any workflow change; it fails on the mistake that caused this.

### Last verified run (2026-12-08)

Locally (aarch64 Linux, Rust 1.100.1, Node 26, PostgreSQL 17, Redis 7), uncommitted working tree: **187 Rust tests pass on SQLite and the same 187 on
PostgreSQL** (6 ignored: illustrative doctests and the scaffold test), nothing skipped; the scaffold test (`new` + `startapp` → compile → migrate →
serve REST) and the benchmark baseline's query-count test pass; **18 Playwright tests pass on both databases**; the release-binary smoke test (UI, admin
API, REST API, offline OpenAPI export, embedded Swagger UI) passes on SQLite and on PostgreSQL with a Redis-backed `worker`; `fmt --check` and
`clippy -D warnings` are clean; the docs-site builds. A mutation spot-check (13 deliberately introduced regressions in scoping, writable-field checks,
`If-Match`, authorization, LIKE escaping, page-size cap, ordering allowlist, route-conflict detection, docs policy, CSRF and the default policy) was caught
by the suites every time. GitHub Actions has not run on this change yet.

Previous run (2026-12-06): 110 Rust tests and 16 Playwright tests on both databases.
