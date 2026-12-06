# Declaring models

```rust
use caravel_orm::AdminModel;
use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "notes")]
#[admin(name = "Note", slug = "notes")]
pub struct Model { /* fields */ }

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}
```

Register it explicitly and write its migration by hand (nothing is generated):
`AdminSite::new(db.clone(), config).register(SeaAdapter::<note::Model>::new(db))?`.

## Struct attributes — `#[admin(...)]`

| Attribute | Required | Meaning |
|---|---|---|
| `name = "Post"` | yes | model name |
| `slug = "posts"` | yes | URL segment, `[a-z0-9_-]+` |
| `verbose_name`, `verbose_name_plural` | no | display names (default: `name`, `name + "s"`) |

## Field attributes — `#[admin(...)]`

| Attribute | Applies to | Meaning |
|---|---|---|
| `max_length = N` | String | single-line string, limit counted in characters, enforced server-side |
| `text` | String | multi-line text, no limit (mutually exclusive with `max_length`; exactly one is required) |
| `blank` | String | allow the empty string (default: required strings must be non-blank) |
| `read_only` | any | shown but never writable by clients |
| `searchable` | String | included in `q=` search (case-insensitive for ASCII on SQLite) |
| `filterable` | any | allow `filter.<field>=value` equality filtering |
| `no_sort` | any | exclude from sorting (`text` fields are never sortable) |
| `label = "…"` | any | display label (default: capitalised field name) |

Types: `i32`, `i64`, `String`, `bool`, and `Option<_>` of those (nullable). Exactly one `#[sea_orm(primary_key)]`
field that is an auto-incrementing integer (never client-writable). Required = editable and not `Option`.
Invalid combinations are compile errors with spans (see `crates/caravel-orm/tests/ui/`).

Keep `max_length` and the migration's `string_len` equal, and **check it in your tests**:

```rust
let problems = caravel_orm::check_schema::<post::Model>(&db).await?;   // after running migrations
assert!(problems.is_empty(), "{problems:#?}");
```

It reports missing/extra columns, type mismatches, `VARCHAR(n)` ≠ `max_length`, nullability and primary-key disagreements.
