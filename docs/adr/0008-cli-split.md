# ADR-0008: CLI — project-side runner plus global tool

**Status:** Accepted

## Context
`migrate`, `runserver` and `createsuperuser` need the project's migrations and models, which only the project's
own binary can link.

## Decision
* `caravel_cli::run::<MyProject>()` is a library entry point. A project's `main` calls it and gains
  `migrate [--status]`, `runserver [--addr] [--behind-tls-proxy] [--trusted-origin]`,
  `createsuperuser`, `createuser`, `grant`, `revoke` and `permissions` (see ADR-0010). `--database-url` / `DATABASE_URL` selects the SQLite file.
* A project implements `Project::admin_site` (its registered models); `router` defaults to `admin_site(..).router()`.
* The global `caravel` binary implements `new <name>` (scaffold with one working `Note` model; path dependencies
  on the framework checkout via `--framework-path`, since nothing is published to crates.io yet) and forwards
  `migrate`, `runserver`, `createsuperuser` to `cargo run --` in the current project.
* Only commands that work are exposed. ADR-0019 later added project-side `makemigrations`, forwarded by the global tool.

## Verification
`examples/blog/tests/cli.rs` (migrate idempotence, refusal of public binds and of pending migrations) and
`crates/caravel-cli/tests/scaffold_e2e.rs` (generate → compile → migrate → refuse public bind; run in CI with
`--ignored`).
