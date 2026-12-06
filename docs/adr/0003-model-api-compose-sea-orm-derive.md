# ADR-0003: Model API — compose SeaORM's derive with `AdminModel`

**Status:** Accepted (outcome of the feasibility spike)

## Question
Can one model declaration safely generate SeaORM-compatible entities, static metadata, field descriptors,
validation information and typed CRUD adapters? Should SeaORM's derives be composed or replaced?

## What was built and tested
`#[derive(AdminModel)]` applied to the same `Model` struct as SeaORM's `DeriveEntityModel`:

```rust
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "blog_posts")]
#[admin(name = "Post", slug = "posts")]
pub struct Model {
    #[sea_orm(primary_key)] pub id: i32,
    #[admin(max_length = 200, searchable)] pub title: String,
    #[admin(text)] pub content: String,
    #[admin(filterable)] pub published: bool,
}
```

The derive generates `impl AdminModel for Model` containing: static `ModelMeta`/`FieldMeta`
(validation information included: type, nullability, `max_length`, `blank`, editability), `to_record`
(typed → JSON), `column_by_name` (allowlist → `Column`), `pk_column`, and `apply` (validated JSON → typed
`ActiveModel` fields via `serde_json::from_value::<FieldType>`). A generic `SeaAdapter<M>` in `caravel-orm`
turns that into typed CRUD behind the object-safe `ModelAdapter`.

Evidence: `crates/caravel-orm/tests/crud.rs` (real SQLite CRUD, validation, mass assignment, LIKE-escaping,
injection), and trybuild suites in `crates/caravel-orm/tests/ui/` — 1 compile-pass and 9 compile-fail cases
with snapshotted diagnostics (missing/composite/non-auto primary key, `String` without `max_length`/`text`,
unsupported types, `text`+`max_length`, unknown attributes, bad slug, missing slug, type-specific attrs on a bool).

## Decision
**Compose, don't replace.** SeaORM keeps generating the entity (`Entity`, `Column`, `ActiveModel`, relations);
`AdminModel` only adds admin metadata and JSON conversion. The two derives coexist on one struct, with separate
helper attributes (`#[sea_orm(..)]` / `#[admin(..)]`).

## What was *not* prototyped
A single attribute macro that *generates the whole SeaORM entity module* from one declaration. It was not
attempted: it would have to reproduce SeaORM's module/`Relation`/`ActiveModelBehavior` plumbing and would couple
Caravel to SeaORM's expansion details, for no capability the composed approach lacks. This is a judgement, not
a measured blocker; it can be revisited without changing the runtime (`AdminModel` is the stable seam).

## Limitations (documented, not hidden)
* The derive assumes `Entity`, `Column`, `ActiveModel` are in scope (SeaORM's own convention) and that the user
  imported `sea_orm::entity::prelude::*` — SeaORM's derive needs it regardless.
* Supported field types: `i32`, `i64`, `String`, `bool`, and `Option<_>` of those. One auto-increment integer
  primary key. No relations, dates, decimals, enums, uniqueness validation.
* The admin metadata (e.g. `max_length`) and the migration (`string_len(200)`) are written separately and **can
  drift**. `caravel_orm::check_schema::<M>(&db)` compares them against SQLite's `PRAGMA table_info` (table/column
  presence, type fit, `VARCHAR(n)` vs `max_length`, nullability, primary key) and the blog runs it in its test suite —
  but it is opt-in per model, and cannot see `CHECK` constraints or triggers.
* `String` fields must state `max_length` or `text` explicitly; this is deliberate.
* Derive-generated code compares column names, so renaming a column via `#[sea_orm(column_name)]` does not
  change the admin field name.

## Consequences
Models are ordinary SeaORM entities; leaving Caravel means deleting one derive.
