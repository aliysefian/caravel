# Development setup

## Toolchains

* Rust stable via rustup (`rust-toolchain.toml` requests rustfmt + clippy). Verified on 1.100.1; MSRV unverified.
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
BIN=/path/to/compiled/mysite node tools/tutorial-screenshots.mjs ../docs-site/src/assets/tutorial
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

Without those variables the suite runs on SQLite and the Redis tests print `SKIPPED`. `scripts/smoke.sh` and the Playwright
run accept `SMOKE_DATABASE_URL` / `SMOKE_REDIS_URL` / `E2E_DATABASE_URL` for the same purpose. Remove the containers with
`docker rm -f caravel-test-pg caravel-test-redis`.

## Test suites

| Suite | Command | What it covers |
|---|---|---|
| core/http unit | `cargo test -p caravel-core -p caravel-http` | validation, allowlists, rate limiter, bind policy, tokens |
| macro + ORM | `cargo test -p caravel-orm` | typed CRUD on real SQLite, injection, LIKE escaping; trybuild pass/fail |
| admin | `cargo test -p caravel-admin` | embedded asset serving, SPA fallback, traversal, cookie/Origin parsing |
| blog integration | `cargo test -p blog` | migrations (incl. schema-vs-metadata check, superuser backfill), CRUD API, validation, SQLi regression, auth, CSRF, rate limits, sessions, headers, ETag/If-Match concurrency, permissions, audit log, CLI |
| scaffold | `cargo test -p caravel-cli --test scaffold_e2e -- --ignored` | generated project compiles and migrates |
| smoke | `scripts/smoke.sh target/release/blog` | release binary with minimal PATH |
| browser | `cd e2e && npx playwright test` | login, Post create/edit/delete, server validation display, search/filter/sort/pagination, XSS-as-text, mobile drawer, two-session edit/delete conflicts, view-only user, audit log page |

### Last verified run (2026-12-06)

Locally (aarch64 Linux, Rust 1.100.1, Node 26, PostgreSQL 17, Redis 7): **110 Rust tests pass on SQLite and again on PostgreSQL**
(6 ignored: illustrative doctests and the scaffold test, which was run separately and passed), nothing skipped; **16 Playwright
tests pass on both databases**; the release-binary smoke test passes on SQLite and on PostgreSQL with a Redis-backed `worker`;
`fmt --check`, `clippy -D warnings`, frontend lint/typecheck and the docs-site build with its link check are clean.

On GitHub, the CI workflow (SQLite and PostgreSQL legs with service containers, release smoke tests, browser tests) and the
Website workflow both pass for the latest commit.
