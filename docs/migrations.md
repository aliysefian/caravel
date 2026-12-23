# Migration workflow

Caravel keeps database changes explicit and version-controlled. `makemigrations` is a file generator, not an automatic
schema manager: it inspects the models registered in `AdminSite`, compares them with the current SQLite or PostgreSQL
database, and writes a SeaORM migration for review. It does not edit `Migrator` and it never runs `migrate`.

## Before generating

1. Register every model that should participate with `AdminSite::register`. In a scaffolded project this is the
   `admin_site` function in `src/lib.rs` (also add `pub mod topic;` at the top of that file):

   ```rust
   let site = site.register(SeaAdapter::<topic::Model>::new(db.clone())).expect("unique slugs");
   ```

   A model that is not registered is not seen, and the command reports `No model changes detected.`
2. Point `DATABASE_URL` at the database whose current schema is the starting point.
3. Apply and commit any migration files that already exist. The generator reads the live database, not pending Rust files.
4. Update the model metadata, including `#[admin(fk = "...")]`, `unique`, or `unique_together` where applicable.

Run the command from the project directory:

```bash
caravel makemigrations --name add_publish_date
```

The suffix must match `[a-z][a-z0-9_]{0,63}`. Files are written to `src/migrator` by default; use `--output-dir` when a
project keeps migrations elsewhere.

## Review and register the file

For a safe diff, the command prints the generated path and the module/registration statements to add to the project
migrator. In a scaffolded project, where the migration vector is named `m`, they look like:

```rust
mod m20261212_120000_add_publish_date;

// Inside Migrator::migrations():
m.push(Box::new(m20261212_120000_add_publish_date::Migration));
```

The command prints `migrations.push(...)`; use the name of the vector in your own file.
The timestamp above is illustrative; use the exact stable name printed by the command. Review both `up` and `down`, add
the module and ordered `Migrator` entry, run the tests, then apply it separately:

```bash
cargo test
caravel migrate --status
caravel migrate
```

Apply a generated migration before running `makemigrations` again; until then, another run writes a second file for
the same change.

Never rename or edit a migration after it has been applied to a shared database. Add a new migration instead.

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

Despite the flag name, this still changes no database. The generated file contains `ALLOW_DESTRUCTIVE = false`, a list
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
length/precision, nullability, primary keys, declared foreign keys and unique indexes. It does not inspect `CHECK`
constraints, triggers, `ON DELETE`/`ON UPDATE`, or partial/expression indexes.
