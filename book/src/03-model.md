# Part 3: Your first model

We will add an **Article** with a title, a body and a "published" switch.

Adding a model is four small steps: describe it, create its table, register it, and test
that the first two agree.

## 1. Describe it

Create `src/article.rs`:

```rust
use caravel_orm::AdminModel;
use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "articles")]
#[admin(name = "Article", slug = "articles")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    #[admin(max_length = 120, searchable)]
    pub title: String,
    #[admin(text)]
    pub body: String,
    #[admin(filterable)]
    pub published: bool,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
```

Two derives sit on one struct. `DeriveEntityModel` is the database ORM
([SeaORM](https://www.sea-ql.org/SeaORM/)); `AdminModel` is Caravel's. The `#[admin(...)]`
attributes say how the admin should treat each field:

| Attribute | Meaning |
|---|---|
| `max_length = 120` | single-line text, at most 120 characters |
| `text` | multi-line text, no limit |
| `searchable` | included in the search box |
| `filterable` | can be filtered (for a bool: All / Yes / No) |

If you forget to say whether a `String` is `max_length` or `text`, the compiler tells you.
That is on purpose — it makes you decide. Every attribute is in the
[model reference](https://github.com/aliysefian/caravel/blob/main/docs/models.md).

## 2. Create its table

Caravel never changes your database behind your back. You write a migration — a small
file you keep in version control. Create `src/migrator/m0002_create_article.rs`:

```rust
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum Articles {
    Table,
    Id,
    Title,
    Body,
    Published,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(Articles::Table)
                .col(ColumnDef::new(Articles::Id).integer().not_null().auto_increment().primary_key())
                .col(ColumnDef::new(Articles::Title).string_len(120).not_null())
                .col(ColumnDef::new(Articles::Body).text().not_null())
                .col(ColumnDef::new(Articles::Published).boolean().not_null().default(false))
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_table(Table::drop().table(Articles::Table).to_owned()).await
    }
}
```

Then add it to the ordered list in `src/migrator.rs`:

```rust
mod m0001_create_note;
mod m0002_create_article;          // new

// ...
        m.push(Box::new(m0001_create_note::Migration));
        m.push(Box::new(m0002_create_article::Migration));   // new
```

> **Never rename or edit a migration after it has run anywhere.** The name is recorded in
> the database. Add a new migration instead.

## 3. Register it

In `src/lib.rs`, declare the module and register the model next to `Note`:

```rust
pub mod article;      // new, at the top with the other `pub mod` lines

    AdminSite::new(db.clone(), config)
        .register(SeaAdapter::<note::Model>::new(db.clone()))
        .expect("unique slugs")
        .register(SeaAdapter::<article::Model>::new(db))   // new
        .expect("unique slugs")
```

## 4. Prove the model and the table agree

You wrote `max_length = 120` in one file and `string_len(120)` in another. Nothing in Rust
stops those from drifting apart, so Caravel ships a check. Create `tests/schema.rs`:

```rust
use caravel_orm::check_schema;
use mysite::{article, migrator::Migrator, note};
use sea_orm_migration::MigratorTrait;

#[tokio::test]
async fn models_match_their_migrations() {
    let db = caravel_orm::connect("sqlite::memory:").await.unwrap();
    Migrator::up(&db, None).await.unwrap();
    assert_eq!(check_schema::<note::Model>(&db).await.unwrap(), Vec::<String>::new());
    assert_eq!(check_schema::<article::Model>(&db).await.unwrap(), Vec::<String>::new());
}
```

```bash
cargo test
```

```text
test models_match_their_migrations ... ok
```

Try breaking it: change `string_len(120)` to `string_len(100)` and run `cargo test` again. The test
fails and says exactly which field disagrees. Put it back.

## Apply and look

```bash
caravel migrate
caravel runserver
```

```text
Applied 1 migration(s).
```

Reload the admin. **Articles** is now in the sidebar, with a search box, a Published
filter, sortable columns, and a form that knows the title is limited to 120 characters.

You wrote one struct and one table definition. That is the whole cost of a new screen.

**Next:** [use the admin →](04-admin.md)
