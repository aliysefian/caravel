# AGENTS.md — working in this repository

Guidance for AI agents and human contributors.

## Ground rules

* **Native Rust only.** No PyO3/Python bindings/Django compatibility layers.
* **Ten framework crates** (`core`, `http`, `orm`, `macros`, `admin`, `auth`, `cli`, `tasks`, `rest`, `web`; the seventh came
  with ADR-0013, the eighth with ADR-0015, the ninth with ADR-0021, the tenth with ADR-0024). Do not add another without an ADR and approval.
  `core` must not depend on any other Caravel crate; `macros` depends on no runtime crate; **`rest` must not depend on
  `admin` or `auth`** (it reaches accounts, sessions, grants and the audit log only through the `caravel_http`
  `Authenticator` / `AuditSink` traits); `auth` owns identity (accounts, sessions, grants, groups, tokens) and depends
  only downward (`core`, `http`, `orm`); `admin` consumes `auth`.
* **No global mutable registries, no `inventory`/`linkme`**, no auto-exposed models. Exposure is `AdminSite::register`.
* **No automatic schema changes.** Migrations are explicit files; no diffing, no destructive automation.
* **Server-side validation is the authority.** Never rely on frontend checks; never widen the editable-field,
  sort, filter or search allowlists without tests.
* **No default credentials**; no weakening of the bind policy (`--behind-tls-proxy`) or auth defaults.
* **Don't claim what isn't tested.** Update `docs/known-issues.md` instead of hiding a limitation. Never publish
  benchmark numbers that weren't measured with `bench/run.sh`, and never claim speedups without that evidence.
* Don't expand scope beyond the vertical slice without approval (see `docs/roadmap.md`; the task backlog with IDs is
  `docs/tasks.md`). ADR-0021…0026, ADR-0028 and ADR-0029 are Accepted, but ADR-0025 is to be built only after `v0.1.0`; ADR-0027 is **Proposed**: a
  Proposed ADR authorizes nothing until its status says Accepted.

## Commands

```bash
(cd crates/caravel-admin/frontend && npm ci && npm run build)   # required before release builds and asset tests
cargo fmt --all && cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p caravel-cli --test scaffold_e2e -- --ignored
cargo build --release --locked -p blog && scripts/smoke.sh target/release/blog
(cd e2e && npx playwright test)
python3 scripts/check-workflows.py                              # before pushing any .github/workflows change
```

## Conventions

* Rust: edition 2024, `rustfmt.toml` in repo, `clippy -D warnings`. Errors via `thiserror`; library code does not panic
  on client input. Internal errors must never reach clients (`ApiError::Internal` carries no detail).
* Every new admin endpoint must go through the `model()` permission guard (and the `Authed` extractor), and every write must
  require `If-Match` and write an audit entry. Test the 401/403/404 matrix.
* Pages (`caravel-web`, which depends on `core` and `http` only): HTML forms go through `caravel_web::Form`, pages through
  `Visitor::page`; `{{ csrf_input }}` in every POST form, never `|safe` on visitor input, and a `RateLimit` on public forms.
* REST (`caravel-rest`): resources default to `ModelPermissions` (the admin's grants) and must stay closed by default; `AllowAny`
  is always written out. Writes to existing objects keep `If-Match` (428/412) and audit. Never widen a `QuerySpec` allowlist, a
  DTO's writable fields or a policy without a test that includes a hostile case. Function-based views must check access themselves
  (`Caller::require…`). Don't add a derive that generates DTOs or policies (ADR-0016).
* Anything backend-specific (SQL, types, errors) must work on **both** SQLite and PostgreSQL: run the suite with
  `CARAVEL_TEST_DATABASE_URL` (and `CARAVEL_TEST_REDIS_URL`) set. Tests that need a service must say `SKIPPED` when it is missing
  (CI fails if anything was skipped).
* New client-controlled input → add a test in `examples/blog/tests/{api,security}.rs` including a hostile case.
* Macro changes → add a trybuild case in `crates/caravel-orm/tests/ui/` (`fail_*.rs` + `.stderr` snapshot; review
  the snapshot text before accepting it).
* Migration names are persisted in user databases: give them explicit stable names; never rename an applied one.
* Anything touching integer binds in SeaORM queries must use one width per SQL text across the admin and REST (sqlx caches prepared
  statements per connection by text: `int4` vs `int8` binds of the same query fail on PostgreSQL). Run the suite on PostgreSQL.
* Frontend: components under `src/components/ui/` come from shadcn (check generated imports — see ADR-0002);
  everything else must stay model-agnostic. `npm run lint` uses `--deny-warnings`.
* Rebuilding the UI requires rebuilding `caravel-admin` (assets are embedded, even in debug builds).

## Pitfalls already hit

* Routes outside `AdminSite::router()` don't get base layers unless wrapped in `caravel_http::apply_base_layers`.
* `scripts/smoke.sh` refuses to run if its port is occupied (a stale server once masked failures).
* `qc.clear()` in the UI detaches the session observer; remove specific queries instead.
* An unparsable workflow file makes GitHub record a zero-job *failure* named after the file path, not an error you can open:
  CI was silently dead from 2026-12-09 to 2026-12-13 because a step name contained an unquoted `: `. Quote such names and
  run `scripts/check-workflows.py`.
