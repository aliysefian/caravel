# ADR-0019: Reviewable `makemigrations`, never automatic schema mutation

**Status:** Accepted (amended 2026-12-23)

## Context

Hand-written migrations remain the clearest source of truth, but repeating model metadata in a migration makes drift
easy. Caravel already has an explicit `AdminSite` registry and portable SQLite/PostgreSQL schema inspection, so the
project-side CLI can compare exactly the models an application chose to register without introducing a global registry.

## Decision

`caravel makemigrations --name <suffix>` compares registered model metadata with the current database and writes a
version-controlled `sea-orm-migration` Rust file. It never applies the file and never edits the project's `Migrator`.
The generated stable migration name is printed with the two explicit registration lines.

Missing tables and plain nullable columns generate executable, reversible operations. The generator orders new tables
by their declared foreign keys and emits unique indexes after table creation.

Changes that can lose data or need application knowledge are review-required: removed columns, required-column
additions, type/nullability/primary-key changes, and changes to foreign-key or unique constraints. By default the command
refuses them. `--allow-destructive` only permits writing a file; that file contains `ALLOW_DESTRUCTIVE = false`, a
human-readable operation list, and a migration placeholder that still refuses to run. The developer must replace the
placeholder with portable forward and reverse operations and deliberately change the flag.

Only models registered through `AdminSite::register` are inspected. The tool does not infer renames, defaults, data
backfills, or application-assigned SQL expressions.

## Amendment (2026-12-23)

This replaces "never edits the project's `Migrator`" above. Pasting the registration by hand, and generating again
before applying, led to migrations that created the same table twice. Now:

* `makemigrations` refuses to run while any registered migration is pending.
* It adds an executable migration to the module that owns the output directory, only when that file has the scaffolded
  shape; otherwise it prints the lines. Guarded review files are never registered.

It still never applies a migration.

## Consequences

Migration files remain explicit, reviewable Rust source and schema application remains a separate `migrate` step.
Projects can use table names that differ from admin slugs. The core crate still has no dependency on another Caravel
crate; table identity is exposed through the existing type-erased adapter contract.

## Verification

`examples/blog/tests/cli.rs` runs initial generation, matching-schema no-op, and destructive drift rejection through
`TestDatabase`, which selects SQLite locally and PostgreSQL in the service-backed CI job. Unit tests cover migration-name
validation, bounded deterministic index names, the non-runnable destructive template and the `Migrator` edit. The CLI
tests also cover the pending-migration refusal and registration.
