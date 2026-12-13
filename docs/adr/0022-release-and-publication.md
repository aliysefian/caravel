# ADR-0022: Release and publication process

**Status:** Proposed (2026-12-13). Gates tasks M4-10…M4-14 in [docs/tasks.md](../tasks.md).

## Context

Nothing is published. Generated projects depend on the framework by path (`caravel new --framework-path`, ADR-0008),
`frontend/dist` is built but not committed (ADR-0007), the workspace version is `0.0.1` with `publish = false`, and
`SECURITY.md` says only `main` receives fixes. Until outsiders can `cargo install caravel-cli`, every later milestone
is tested only by the people who build from source.

## Decision (proposed)

### Versions

* All framework crates share one version (`[workspace.package].version`) and are released together, even if a crate did
  not change. SemVer applies from `0.1.0`: breaking changes bump the minor version while `0.x`.
* The MSRV (`rust-version`, 1.98 today) may rise in a minor release, never in a patch; the CHANGELOG says so.
* The CHANGELOG keeps its *Keep a Changelog* structure; a release moves `[Unreleased]` under a dated heading. No release
  without a CHANGELOG section, and no CHANGELOG line that is not covered by a test or a doc.

### Packaging

* `caravel-admin` lists `frontend/dist/**` in `package.include`; its `build.rs` already fails a release build without
  `dist/index.html`, so `cargo package` fails if the UI was not built first. The release workflow builds the UI, then runs
  `cargo publish --dry-run` for every crate in dependency order (`core`, `macros`, `http`, `orm`, `admin`, `tasks`,
  `rest`, `cli`) before publishing anything.
* `caravel new` defaults to registry dependencies pinned to the CLI's own version; `--framework-path` remains for
  framework development. `scaffold_e2e` gains a registry-mode variant that runs on tagged builds.
* The `caravel-cli` binary is also attached to the GitHub Release for Linux x86_64 / aarch64 and macOS, with
  build-provenance attestations (`actions/attest-build-provenance`); checksums are listed in the release notes.

### Process

1. `main` green on GitHub (all five CI jobs).
2. Bump the workspace version, finalize the CHANGELOG section, update `docs/known-issues.md`.
3. Tag `vX.Y.Z`; the release workflow publishes crates, builds binaries, attests and creates the GitHub Release.
4. `SECURITY.md` names the supported minor versions (the latest minor receives fixes; the previous one receives security
   fixes for 90 days once `1.0` exists; before that, latest only).
5. Security fixes: private report → fix on a private fork if needed → patch release → GitHub Security Advisory and a
   RustSec advisory for the affected crate.

Crate names `caravel-core`, `-http`, `-orm`, `-macros`, `-admin`, `-cli` were free on 2026-12-06; `caravel-tasks` and
`caravel-rest` (and `caravel-auth`, ADR-0021) must be checked again before the first publish. The bare name `caravel` is taken
and will not be used.

## Alternatives considered

* **Independent per-crate versions.** Rejected for now: the crates are co-developed and the lockstep rule keeps
  `caravel new` trivially consistent. Revisit at 1.0.
* **`cargo-dist`.** Attractive; deferred until the first manual release has shown what the workflow must do. Nothing
  here prevents adopting it.
* **Committing `frontend/dist`.** Rejected: binary churn in every UI commit and a second source of truth for the assets.

## Consequences

* A release workflow (`.github/workflows/release.yml`) joins CI and Website; it must pass the same local YAML check
  (`scripts/check-workflows.py`) before pushing.
* `publish = false` is removed from the workspace; ADR-0008 and ADR-0007 are amended by this ADR.
* The project gains obligations it does not have today: a support window, advisories, and never renaming a published
  migration or breaking a published API without a minor bump.
