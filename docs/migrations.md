# Migration workflow

Caravel keeps database changes explicit and version-controlled. `makemigrations` is a file generator, not an automatic
schema manager: it inspects the models registered in `AdminSite`, compares them with the current SQLite or PostgreSQL
database, writes a SeaORM migration for review and adds it to `Migrator`. It never runs `migrate`.

## Before generating

1. Register every model that should participate with `AdminSite::register`. In a scaffolded project this is the
   `admin_site` function in `src/lib.rs` (also add `pub mod topic;` at the top of that file):

   ```rust
   let site = site.register(SeaAdapter::<topic::Model>::new(db.clone())).expect("unique slugs");
   ```

   A model that is not registered is not seen, and the command reports `No model changes detected.`
2. Point `DATABASE_URL` at the database whose current schema is the starting point.
3. Run `migrate`. The generator reads the live database, not pending Rust files, so it refuses to run while any
   registered migration is pending.
4. Update the model metadata, including `#[admin(fk = "...")]`, `unique`, or `unique_together` where applicable.

Run the command from the project directory:

```bash
caravel makemigrations --name add_publish_date
```

The suffix must match `[a-z][a-z0-9_]{0,63}`. Files are written to `src/migrator` by default; use `--output-dir` when a
project keeps migrations elsewhere.

## Review the file

For a safe diff, the command writes the migration and registers it in `src/migrator.rs` (or `migrator/mod.rs`):

```rust
mod m20261212_120000_add_publish_date;

// Inside Migrator::migrations():
m.push(Box::new(m20261212_120000_add_publish_date::Migration));
```

The timestamp above is illustrative. Registration is automatic only when that file has the shape `caravel new`
generates: top-level `mod m...;` lines, `let mut m = ...;` and a final `m` on its own line. Otherwise the command changes
nothing there and prints the two lines to add. Review both `up` and `down`, run the tests, then apply separately:

```bash
cargo test
caravel migrate --status
caravel migrate
```

To discard a generated file before applying it, delete the file and its two lines. Never rename or edit a migration after
it has been applied to a shared database. Add a new migration instead.

## What can be generated directly

The generator can emit reversible operations for:

* entirely new registered tables, ordered by declared foreign keys;
* their declared foreign keys and unique indexes;
* plain nullable columns added to an existing table.

It prints `No model changes detected.` and writes no file when the registered metadata matches the live schema.

## Changes that require manual review

Caravel refuses to write a normal executable migration when a change can lose data or requires application knowledge.
This includes removed columns, required-column additions, type/nullability/primary-key changes, and changed foreign-key
or unique constraints.

To inspect a proposed file, rerun with:

```bash
caravel makemigrations --name reshape_articles --allow-destructive
```

Despite the flag name, this still changes no database, and a guarded file is **not** added to `Migrator`. The generated file contains `ALLOW_DESTRUCTIVE = false`, a list
of detected operations, and placeholders that refuse to run. Replace those placeholders with portable forward and reverse
operations, handle defaults or data backfills explicitly, and only then change the guard deliberately.

Caravel does not infer renames, defaults, backfills, SQL expressions, or cyclic foreign-key creation. Write those
migrations by hand. See [ADR-0019](adr/0019-reviewable-makemigrations.md) for the safety decision.

## Keep a schema test

Generation helps during development; `check_schema` remains the inexpensive regression check for CI:

```rust
let problems = caravel_orm::check_schema::<article::Model>(&db).await?;
assert!(problems.is_empty(), "{problems:#?}");
```

Run it after applying all migrations on both supported database backends. It checks columns, compatible types,
length/precision, nullability, primary keys, declared foreign keys and unique indexes. It does not inspect
`ON DELETE`/`ON UPDATE` or partial/expression indexes.

Rules that metadata does not know, `CHECK` constraints and triggers, have a check of their own: declare what you expect and
`check_table_rules` reports what is missing or undeclared:

```rust,ignore
let problems = caravel_orm::check_table_rules::<post::Model>(&db, &["body_not_empty"]).await?;
assert!(problems.is_empty(), "{problems:#?}");
```

Give every `CHECK` a name: one without is always reported.
