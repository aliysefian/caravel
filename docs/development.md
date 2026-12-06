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

## Website and tutorial

`site/` is the hand-written landing page, `book/` the [mdBook](https://rust-lang.github.io/mdBook/) tutorial; the
`Website` workflow builds both and deploys them to GitHub Pages (one-time setup: *Settings → Pages → Source: GitHub
Actions*).

```bash
cargo install mdbook --locked --version 0.5.4
mdbook serve book                      # live tutorial preview
mdbook build book --dest-dir "$PWD/_site/tutorial" && cp -r site/. _site/   # what CI assembles
(cd e2e && BLOG_BIN=../target/release/blog node tools/screenshots.mjs ../site/img)   # regenerate screenshots
```

Every command in the tutorial was run against a generated project; when you change CLI output or the scaffold,
re-walk it (the `scaffold_e2e` test covers generation, not the prose).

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

### Last local run (aarch64 Linux, Rust 1.100.1, Node 26)

All suites above passed locally on 2026-12-06: 80 Rust tests (4 ignored: illustrative doctests and the scaffold test,
which was run separately and passed), 14 Playwright tests, the smoke test, `fmt --check` and `clippy -D warnings`
clean, frontend lint and typecheck clean. The GitHub Actions workflow itself has **not** been executed (no remote
yet); it runs the same commands.
