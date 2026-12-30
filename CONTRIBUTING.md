# Contributing

Thanks for considering a contribution. This page is the short version; [AGENTS.md](AGENTS.md) has the full set of
rules that both humans and AI agents working on the repository must follow.

## Before you start

* Open an issue first for anything beyond a small fix. The project deliberately keeps a narrow scope
  (see [docs/roadmap.md](docs/roadmap.md) and pick a task ID from [docs/tasks.md](docs/tasks.md)); features outside it
  need agreement before code, and tasks marked ⏸ need their ADR accepted first.
* Security problems go through [SECURITY.md](SECURITY.md), not issues.

## Setup

See [docs/development.md](docs/development.md). In short: Rust stable, Node ≥ 22 (build time only), then

```bash
(cd crates/caravel-admin/frontend && npm ci && npm run build)
cargo build --workspace
```

## Checks that must pass

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p caravel-cli --locked --test scaffold_e2e -- --ignored
(cd crates/caravel-admin/frontend && npm run lint && npx tsc -b)
cargo build --release --locked -p blog && scripts/smoke.sh target/release/blog
(cd e2e && npm ci && npx playwright install chromium && npx playwright test)
```

CI runs the same commands ([.github/workflows/ci.yml](.github/workflows/ci.yml)).

## Rules of the house

* **Never trust the client.** Validation, permission checks, allowlists and preconditions live on the server.
  New client-controlled input needs a hostile test case.
* **Every admin endpoint** goes through the `Authed` extractor and the `model()` permission guard; every write requires
  `If-Match` and writes an audit entry. Test the 401 / 403 / 404 matrix.
* **Migrations are explicit files** with stable names. Never rename or edit a migration that could already be applied
  somewhere.
* **Macro changes** need a trybuild case (`crates/caravel-orm/tests/ui/`). Read the `.stderr` snapshot before accepting it.
* **Don't claim what isn't tested.** Add limitations to `docs/known-issues.md`. Never commit benchmark numbers that
  were not produced by `bench/run.sh`, with their `environment.txt`.
* **Significant decisions get an ADR** in `docs/adr/` (copy the structure of an existing one).
* **No new framework crate** without an ADR and prior agreement (the limit is ten: `core`, `http`, `orm`, `macros`,
  `admin`, `auth`, `cli`, `tasks`, `rest`, and `web`, authorized by the Accepted ADR-0024).
* Frontend components under `src/components/ui/` come from shadcn; check their imports (see ADR-0002). Everything else in
  the UI must stay model-agnostic.

## Release and versioning (ADR-0022)

* All framework crates share one version (`[workspace.package].version`) and are released together, even if a crate did
  not change. SemVer applies from `0.1.0`: while in `0.x`, breaking changes bump the minor version.
* The MSRV (`rust-version`, 1.98 today) may rise in a minor release, never in a patch; the CHANGELOG says so.
* A release moves `[Unreleased]` under a dated CHANGELOG heading; no release without a CHANGELOG section, and no
  CHANGELOG line that is not covered by a test or a doc. The release workflow publishes crates in dependency order
  (`core`, `macros`, `http`, `orm`, `admin`, `tasks`, `rest`, `cli`) after a `cargo publish --dry-run` pass, builds the
  UI first, and attaches attested CLI binaries to the GitHub Release.
* Once published: never rename an applied migration and never break a published API without a minor bump.
  `SECURITY.md` names the supported versions.

## Public API stability and deprecation (M6-01)

The public surface is everything `pub` that a project depending on the framework crates can reach. The rules
that keep additions non-breaking:

* **Open sets are `#[non_exhaustive]`.** Every enum whose variant set may grow carries the attribute: all error
  types (`AdapterError`, `ApiError`, `BindError`, `RestError`, `BuildError`, `AuthError`, `TokenError`,
  `GroupError`, `ResetError`, `PermissionError`, `CliError`, `ScaffoldError`, `RegisterError`, `TaskError`,
  `CronError`, `MailError`, `MessageError`, `CacheError`,
  `FixtureError`, `UploadError`, `StaticFileError`), `SettingSource` and `SmtpSecurity`, `TableRule` and `TableRuleKind`, the field vocabulary (`FieldKind`, `FilterOperator`, `FilterOp`),
  the permission vocabulary (`Action`, `Grant`, `Operation`) and the CLI commands (`Command`, `OpenapiCommand`). Adding a variant to one
  of these is a **minor** release; downstream code matching them must already carry a wildcard arm, and every
  cross-crate match in this repository does.
* **Closed enums stay exhaustive.** `SortDirection`, `RowOp`, `PayloadMode`, `Patch`, `IfMatch`, `TrailingSlash`,
  `DocsAccess` and `Scope` have mathematically closed variant sets; adding a variant to any of them is a breaking
  change and needs an ADR first.
* **Config structs grow behind `Default`.** `AdminConfig` is `#[non_exhaustive]`: build it with
  `AdminConfig::default()` and set the fields — struct literals are a compile error outside the defining crate,
  now and forever. Metadata structs (`ModelMeta`, `FieldMeta`) are constructed only by the derive macro, which
  ships in lockstep with the crate that defines them; application code never literals them.
* **Extension-point traits stay open.** `ModelAdapter`, `RowPolicy`, `Authenticator`, `AuditSink`, `RateLimit`,
  `Project`, `AdminModel`, `Validate`, `Permission`, `ModelResource`, `Pagination`, `Storage`, `ActionInput` and
  `ActionOutput` are seams for application code (ADR-0004, ADR-0021, ADR-0023). Never seal one and never add a
  *required* method to it: grow the surface with a new trait or a defaulted method instead.
* **Deprecation.** Anything removed or changed incompatibly is first marked `#[deprecated]` (or announced in the
  CHANGELOG) for at least one minor release, with a migration note. Removal never happens in the same release
  that announces the deprecation.
* **Enforcement.** The CI `semver` job runs `cargo semver-checks` against the latest `v*` tag (pinned to a
  known-good version, forced to a minor release type so checks run even without a version bump); it skips until
  the first release tag exists (M4-13). A breaking change that reaches `main` without an ADR fails that job.

## Commits and pull requests

* Small, focused commits with a message that explains *why*.
* Fill in the pull request template; link the issue; list the checks you ran.
* Update docs in the same PR as the behaviour they describe.

## License

By contributing you agree that your contributions are licensed under the project's dual
[MIT](LICENSE-MIT) / [Apache-2.0](LICENSE-APACHE) license.
