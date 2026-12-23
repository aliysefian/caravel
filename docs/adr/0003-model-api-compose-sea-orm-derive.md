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
injection), field/relation fixtures in `crates/caravel-orm/tests/`, and trybuild suites in
`crates/caravel-orm/tests/ui/` with snapshotted diagnostics for unsupported types and invalid attribute combinations.

## Decision
**Compose, don't replace.** SeaORM keeps generating the entity (`Entity`, `Column`, `ActiveModel`, relations);
`AdminModel` only adds admin metadata and JSON conversion. The two derives coexist on one struct, with separate
helper attributes (`#[sea_orm(..)]` / `#[admin(..)]`).

## What was *not* prototyped
A single attribute macro that *generates the whole SeaORM entity module* from one declaration. It was not
attempted: it would have to reproduce SeaORM's module/`Relation`/`ActiveModelBehavior` plumbing and would couple
Caravel to SeaORM's expansion details, for no capability the composed approach lacks. This is a judgement, not
a measured blocker; it can be revisited without changing the runtime (`AdminModel` is the stable seam).

## Current boundaries
* The derive assumes `Entity`, `Column`, `ActiveModel` are in scope (SeaORM's own convention) and that the user
  imported `sea_orm::entity::prelude::*` — SeaORM's derive needs it regardless.
* The original vertical slice supported only `i32`, `i64`, `String`, `bool` and `Option<_>`. The same composed design now
  supports dates, times, UTC date-times, precision-bounded decimals, active enums, UUID primary keys, JSON, foreign-key
  metadata, one-to-one uniqueness and explicit junction models. Composite and application-assigned primary keys remain
  unsupported; nested relation writes are depth-1 and create-only (see the amendment below).
* The admin metadata (e.g. `max_length`) and the migration (`string_len(200)`) are written separately and **can
  drift**. `caravel_orm::check_schema::<M>(&db)` compares them against SQLite or PostgreSQL (table/column presence,
  type fit, length/precision, nullability, primary key, declared foreign keys and unique indexes). It is opt-in per
  model and cannot see `CHECK` constraints, triggers, `ON DELETE`/`ON UPDATE`, or partial/expression indexes.
* `String` fields must state `max_length` or `text` explicitly; this is deliberate.
* Derive-generated code compares column names, so renaming a column via `#[sea_orm(column_name)]` does not
  change the admin field name.

## Consequences
Models are ordinary SeaORM entities; leaving Caravel means deleting one derive.

## Amendment (2026-12-23): nested relation writes (task M4-32)

The boundary "nested relation writes remain application-owned" is amended: the admin model API now supports them,
with the same composed design and no new crate.

* A repeatable struct attribute `#[admin(nested = "child_slug")]` declares that a create body may carry the child's
  records under the child's slug. The slug is validated at derive time (non-empty lowercase ASCII `[a-z0-9_-]`,
  no duplicates); the wire key is the child's registered slug. Undeclared keys stay unknown-field rejections:
  nested writes are explicit, never implicit.
* Depth 1: nested arrays are only the top level of the body. Keys inside a child object hit the child adapter's
  own unknown-field validation. Create-only: `PUT`/`PATCH` reject the key as unknown. Shape: a JSON array of at
  most `MAX_BULK_ITEMS` objects, else a 422 keyed by the child's slug.
* The parent's primary key is injected into every child foreign-key field pointing at the parent, overwriting any
  client-supplied value; a child with no such field is a server misconfiguration (500, logged). Each child passes
  the same `model()` permission guard (404 unregistered/unviewable, 403 viewable-but-no-Add), checked before the
  transaction opens. Parent and children are created in one transaction with one audit entry per row, on both
  SQLite and PostgreSQL.
* REST is unaffected: DTOs and their writes remain application-owned (ADR-0003's original position there stands).
