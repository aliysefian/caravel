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

Register it explicitly and write its migration by hand, or generate a reviewable starting point with
`caravel makemigrations --name <suffix>` (it adds the file to your `Migrator` but never applies it):
`AdminSite::new(db.clone(), config).register(SeaAdapter::<note::Model>::new(db))?`.
In a scaffolded project, add the `register` line to the `admin_site` function in `src/lib.rs`; see the
[migration workflow](migrations.md).

## Struct attributes — `#[admin(...)]`

| Attribute | Required | Meaning |
|---|---|---|
| `name = "Post"` | yes | model name |
| `slug = "posts"` | yes | URL segment, `[a-z0-9_-]+` |
| `verbose_name`, `verbose_name_plural` | no | display names (default: `name`, `name + "s"`) |
| `full_text = "index_name"` | no | opt into backend-native search for `searchable` fields; requires an explicit matching migration |
| `nested = "child_slug"` | no | repeatable; accepts a child's records in the create body under the child's slug (see [nested relation writes](#nested-relation-writes)) |

## Field attributes — `#[admin(...)]`

| Attribute | Applies to | Meaning |
|---|---|---|
| `max_length = N` | String | single-line string, limit counted in characters, enforced server-side |
| `max_digits = N`, `decimal_places = N` | Decimal | required precision and scale; decimals use JSON strings to preserve precision |
| `min = value`, `max = value` | integer, Decimal, date, time, date-time | inclusive server-side bounds; temporal and decimal bounds may be string literals |
| `pattern = "..."` | String | Rust regular expression, compiled and rejected at derive time if invalid |
| `validator = "path"` | editable non-PK fields | custom typed field validator, called after declarative validation |
| `choices = "value:Label,..."` | SeaORM active enum | accepted wire values and select labels; values must be unique |
| `text` | String | multi-line text, no limit (mutually exclusive with `max_length`; exactly one is required) |
| `blank` | String | allow the empty string (default: required strings must be non-blank) |
| `read_only` | any | shown but never writable by clients |
| `searchable` | String | included in `q=` search; substring fallback unless model-level `full_text` is configured |
| `filterable` | non-JSON fields | allow exact/repeated-value filtering; numeric and temporal fields also receive inclusive range bounds |
| `no_sort` | any | exclude from sorting (`text` fields are never sortable) |
| `label = "…"` | any | display label (default: capitalised field name) |
| `fk = "slug"` | integer or UUID | registered target model's admin slug; enables related-record selection when viewable |
| `fk_table = "table"` | fk | database table name if different from the target slug (for schema checking) |
| `fk_column = "column"` | fk | target primary-key column if it is not `id` |
| `image` | `Option<String>` | an uploaded PNG, JPEG, GIF or WebP; the column holds a storage key ([media.md](media.md)) |
| `file` | `Option<String>` | an uploaded file; `accept` is required |
| `accept = "pdf, txt"` | `image`, `file` | allowed extensions |
| `max_bytes = N` | `image`, `file` | largest upload; default 5 MiB, at most 32 MiB |
| `unique` | any non-PK | expect a database unique constraint or index (one-to-one fields) |

### Primary keys

A model has one primary key: an auto-increment integer, or a UUID that the framework generates. Keys of several columns, and keys
that the application or a client chooses, are not supported and will not be
([ADR-0026](adr/0026-composite-and-app-assigned-primary-keys.md)). The derive refuses them. Give such a model a normal key and
make the value from outside unique:

* one column, such as a country code: a field with `#[admin(unique)]` and a unique index;
* several columns, such as a table that connects two models: `unique_together = "post_id,tag_id"` and a unique index over both.

### Uniqueness and model rules

At the model level, `unique_together = "field_a,field_b"` may be repeated for
composite unique indexes. `clean = "path"` installs a model-level validator over
the complete candidate record, including stored values merged with a PATCH.

`full_text = "name"` is deliberately only metadata. On SQLite the migration must create an FTS5 external-content
virtual table with that name and triggers that synchronize every searchable column. On PostgreSQL the migration must create
a GIN index over the matching `to_tsvector('simple', ...)` expression. Caravel binds the search phrase as a parameter and
uses `MATCH` or `phraseto_tsquery`; it never creates or changes either index automatically. See the blog migration for a
working backend-specific example.

Migrations remain explicit: metadata never creates
foreign keys or indexes. `check_schema` checks these declarations on SQLite and
PostgreSQL, including their target table/column. It does not check `ON DELETE`,
`ON UPDATE`, or partial/expression indexes.

Types: `i32`, `i64`, `String`, `bool`, SeaORM/chrono `Date`, `ChronoTime`/`NaiveTime`, UTC `DateTime`, `Decimal`, SeaORM active enums,
`Uuid`, `Json`, and `Option<_>` of those (nullable). Dates, times and date-times use ISO 8601 strings; decimals use strings;
UUIDs use canonical hyphenated strings; JSON stays native JSON. Date-times require an RFC 3339 timezone.

Exactly one `#[sea_orm(primary_key)]` is required. It may be an auto-incrementing integer or a UUID declared with
`auto_increment = false`; Caravel generates UUID v4 values before insert. Primary keys are never client-writable.
Required = editable and not `Option`. Invalid combinations are compile errors with spans (see
`crates/caravel-orm/tests/ui/`).

Custom validators use these signatures:

```rust
fn validate_slug(value: &String) -> Result<(), &'static str> {
    if value == "admin" { Err("This slug is reserved.") } else { Ok(()) }
}

fn clean_article(values: &caravel_orm::JsonMap, errors: &mut caravel_orm::ValidationErrors) {
    if values.get("status") == Some(&serde_json::json!("published"))
        && values.get("published_at").is_some_and(serde_json::Value::is_null)
    {
        errors.add("published_at", "Published articles need a publication date.");
    }
}
```

A field validator receives `&FieldType` and returns `Result<(), E>` where `E: Into<String>`.
The model hook adds one or more field errors, using `ValidationErrors::NON_FIELD` for a rule that
does not belong to one field. Admin and REST model writes run these hooks after a DTO has been
mapped into the SeaORM active model. Function-based REST views remain responsible for their own
validation.

`unique` and `unique_together` are checked against the write transaction before insert or update,
and updates exclude the current primary key. This gives normal duplicate writes field-level `422`
errors. The database unique constraint is still required and remains authoritative for concurrent
races; a race that reaches the constraint may use the adapter's generic constraint response.

Example extended fields:

```rust
#[derive(Clone, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum, serde::Serialize, serde::Deserialize)]
#[sea_orm(rs_type = "String", db_type = "String(StringLen::N(16))")]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[sea_orm(string_value = "draft")]
    Draft,
    #[sea_orm(string_value = "published")]
    Published,
}

#[sea_orm(primary_key, auto_increment = false)]
pub id: Uuid,
pub event_date: Date,
pub event_time: ChronoTime,
pub occurred_at: DateTimeUtc,
#[sea_orm(column_type = "Decimal(Some((10, 2)))")]
#[admin(max_digits = 10, decimal_places = 2, min = "0.00", max = "99999999.99")]
pub amount: Decimal,
#[admin(choices = "draft:Draft,published:Published")]
pub status: Status,
pub metadata: Json,
```

Keep `max_length` and the migration's `string_len` equal, and **check it in your tests**:

```rust
let problems = caravel_orm::check_schema::<post::Model>(&db).await?;   // after running migrations
assert!(problems.is_empty(), "{problems:#?}");
```

It reports missing/extra columns, type mismatches, `VARCHAR(n)` ≠ `max_length`, nullability and primary-key disagreements.
For `CHECK` constraints and triggers see `check_table_rules` in [migrations.md](migrations.md).

## Relations between models

Declare relations with SeaORM's `DeriveRelation` and `Related`, alongside
`AdminModel`. The foreign-key column is a normal integer field in the child
model, so Caravel validates and writes it through the usual CRUD adapter.
The relationship itself is not a JSON field; child records can only be created
alongside a parent when the parent declares them with `nested` (below).

For example, with two model modules `author` and `book`:

```rust
// author.rs
use caravel_orm::AdminModel;
use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "authors")]
#[admin(name = "Author", slug = "authors")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    #[admin(max_length = 50)]
    pub name: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(has_many = "super::book::Entity")]
    Books,
}
impl Related<super::book::Entity> for Entity {
    fn to() -> RelationDef { Relation::Books.def() }
}
impl ActiveModelBehavior for ActiveModel {}
```

```rust
// book.rs
use caravel_orm::AdminModel;
use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "books")]
#[admin(name = "Book", slug = "books")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    #[admin(max_length = 80)]
    pub title: String,
    #[admin(fk = "authors", filterable)]
    pub author_id: i32,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::author::Entity",
        from = "Column::AuthorId",
        to = "super::author::Column::Id"
    )]
    Author,
}
impl Related<super::author::Entity> for Entity {
    fn to() -> RelationDef { Relation::Author.def() }
}
impl ActiveModelBehavior for ActiveModel {}
```

Create both tables in an explicit migration. The `books.author_id` column must
have a database foreign-key constraint referencing `authors.id` (and an explicit
`ON DELETE` rule appropriate for the application); the Rust relation declaration
does not create that constraint. Register each model independently with
`AdminSite::register` to expose it in the admin. The child record's JSON contains
`author_id`, not `author`.

SeaORM queries can then traverse either direction:

```rust
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

let book = book::Entity::find().filter(book::Column::Id.eq(1_i64))
    .one(&db).await?.unwrap();
let author = book.find_related(author::Entity).one(&db).await?;
let books = author::Entity::find().filter(author::Column::Id.eq(1_i64))
    .one(&db).await?.unwrap()
    .find_related(book::Entity).all(&db).await?;
```

### Nested relation writes

A parent model may declare, with the repeatable struct attribute
`#[admin(nested = "child_slug")]`, that a create body for it may carry a JSON
array of the child's records under the child's slug:

```rust
#[admin(name = "Author", slug = "authors", nested = "books")]
pub struct Model { /* … */ }
```

`POST /admin/api/models/authors/records` then accepts `{"name": "Ada",
"books": [{"title": "X"}, …]}` and creates the parent and every child in one
transaction, with one audit entry per row. The rules are deliberately strict:

* **Explicit, never implicit.** Only declared slugs are accepted; an undeclared
  key stays an unknown-field rejection (422). One slug per declaration;
  duplicates and malformed slugs fail at compile time.
* **Depth 1.** Nested arrays are only the top level of the body. A key inside a
  child object is rejected by the child's own field validation.
* **Create only.** `PUT`/`PATCH` reject the nested key as unknown; there is no
  nested replace, cascade or deletion.
* **Shape and bound.** The value must be a JSON array of objects with at most
  100 items (the bulk bound); anything else is a 422 keyed by the child's slug.
* **The server owns the link.** The parent's primary key is injected into every
  foreign-key field the child declares toward the parent, overwriting any
  client-supplied value. A child the server cannot link (no FK field pointing
  at the parent) is a server misconfiguration: 500, logged.
* **Permissions.** Each child passes the same guard as any other write: an
  unregistered or unviewable child model is a 404; viewable but not addable is
  a 403. The check happens before anything is written, so a rejected body
  leaves no trace.

### One-to-one

Give the child a `belongs_to` relation and a unique foreign key. Give the
parent a `has_one` relation. The constraint is essential: a `has_one` Rust
declaration alone does not prevent duplicate children.

```rust
// In profile::Model (the child):
#[admin(fk = "people", unique)]
pub person_id: i32,
// In profile::Relation: belongs_to person, from PersonId to person::Column::Id.
// In person::Relation: has_one profile.
// Migration: person_id INTEGER NOT NULL UNIQUE REFERENCES people(id).
```

### Many-to-many

Use a junction model with two `belongs_to` foreign keys and an explicit unique
index on the pair. A junction model exposed through the admin needs its own
auto-increment integer primary key; each link is then a normal audited record.

```rust
#[sea_orm(table_name = "article_labels")]
#[admin(name = "ArticleLabel", slug = "article_labels", unique_together = "article_id,label_id")]
pub struct Model {
    #[sea_orm(primary_key)] pub id: i32,
    #[admin(fk = "articles")] pub article_id: i32,
    #[admin(fk = "labels")] pub label_id: i32,
}
// Migration: two REFERENCES constraints plus UNIQUE (article_id, label_id).
```

Define the junction's `Related` impls for each target, then implement
`Related<OtherEntity>` on each endpoint with `to()` through the junction and
`via()` through the reversed link. A fully tested example is in
`crates/caravel-orm/tests/relations.rs`.

The admin selects and displays foreign keys for registered targets the user may
view, with a paginated search when the target has a searchable field. It still
sends scalar IDs. REST write DTOs do the same; nested object bodies are rejected
unless the application defines a separate endpoint for them. REST response DTOs
can expose related objects through an explicit `IncludeSpec` and a batched
`serialize_many` implementation; see [rest-framework.md](rest-framework.md#related-objects).
