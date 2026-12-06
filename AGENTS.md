# AGENTS.md — working in this repository

Guidance for AI agents and human contributors.

## Ground rules

* **Native Rust only.** No PyO3/Python bindings/Django compatibility layers.
* **Seven framework crates** (`core`, `http`, `orm`, `macros`, `admin`, `cli`, `tasks`; the seventh came with ADR-0013). Do
  not add another without an ADR and approval. `core` must not depend on any other Caravel crate; `macros` depends on no runtime crate.
* **No global mutable registries, no `inventory`/`linkme`**, no auto-exposed models. Exposure is `AdminSite::register`.
* **No automatic schema changes.** Migrations are explicit files; no diffing, no destructive automation.
* **Server-side validation is the authority.** Never rely on frontend checks; never widen the editable-field,
  sort, filter or search allowlists without tests.
* **No default credentials**; no weakening of the bind policy (`--behind-tls-proxy`) or auth defaults.
* **Don't claim what isn't tested.** Update `docs/known-issues.md` instead of hiding a limitation. Never publish
  benchmark numbers that weren't measured with `bench/run.sh`, and never claim speedups without that evidence.
* Don't expand scope beyond the vertical slice without approval (see `docs/roadmap.md`).

## Commands

```bash
(cd crates/caravel-admin/frontend && npm ci && npm run build)   # required before release builds and asset tests
cargo fmt --all && cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p caravel-cli --test scaffold_e2e -- --ignored
cargo build --release --locked -p blog && scripts/smoke.sh target/release/blog
(cd e2e && npx playwright test)
```

## Conventions

* Rust: edition 2024, `rustfmt.toml` in repo, `clippy -D warnings`. Errors via `thiserror`; library code does not panic
  on client input. Internal errors must never reach clients (`ApiError::Internal` carries no detail).
* Every new admin endpoint must go through the `model()` permission guard (and the `Authed` extractor), and every write must
  require `If-Match` and write an audit entry. Test the 401/403/404 matrix.
* Anything backend-specific (SQL, types, errors) must work on **both** SQLite and PostgreSQL: run the suite with
  `CARAVEL_TEST_DATABASE_URL` (and `CARAVEL_TEST_REDIS_URL`) set. Tests that need a service must say `SKIPPED` when it is missing
  (CI fails if anything was skipped).
* New client-controlled input → add a test in `examples/blog/tests/{api,security}.rs` including a hostile case.
* Macro changes → add a trybuild case in `crates/caravel-orm/tests/ui/` (`fail_*.rs` + `.stderr` snapshot; review
  the snapshot text before accepting it).
* Migration names are persisted in user databases: give them explicit stable names; never rename an applied one.
* Frontend: components under `src/components/ui/` come from shadcn (check generated imports — see ADR-0002);
  everything else must stay model-agnostic. `npm run lint` uses `--deny-warnings`.
* Rebuilding the UI requires rebuilding `caravel-admin` (assets are embedded, even in debug builds).

## Pitfalls already hit

* Routes outside `AdminSite::router()` don't get base layers unless wrapped in `caravel_http::apply_base_layers`.
* `scripts/smoke.sh` refuses to run if its port is occupied (a stale server once masked failures).
* `qc.clear()` in the UI detaches the session observer; remove specific queries instead.
* Vite scaffold leftovers (`frontend/public/icons.svg`, `frontend/src/assets/`, `frontend/README.md`) are unused.
