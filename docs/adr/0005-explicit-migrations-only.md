# ADR-0005: Explicit, version-controlled migrations only

**Status:** Accepted (amended by ADR-0019)

## Decision
Schema changes are `sea-orm-migration` files committed to the repository. The framework never alters schema
automatically and never runs destructive steps on its own. ADR-0019 adds an opt-in command that diffs explicitly
registered models and writes a reviewable file; it does not apply or register that file.
`migrate` applies pending migrations (idempotent); `migrate --status` lists them; `runserver` refuses to start while
migrations are pending. `down` is available to library users through `MigratorTrait` but is not a CLI command.

The admin's own tables ship as `caravel_admin::migrations()`, which applications prepend to their migrator, so a
single `migrate` applies everything. The admin migration has an **explicit, stable name**
(`m20260101_000000_caravel_admin_auth`) rather than one derived from a file name, because names are persisted in
user databases. (An early run recorded it as `migration`; caught and fixed before any release.)

## Verification
`examples/blog/tests/migrations.rs`: expected schema (columns, NOT NULL, `VARCHAR(200)`), repeat runs preserve
records across fresh connections, and a partially-applied state resumes without losing rows.
