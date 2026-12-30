//! Constraint failures caused by client data are 422s with a readable message, never 500s.

use caravel_core::etag;
use caravel_orm::{
    AdapterError, AdminModel, ModelAdapter, RowCaller, SeaAdapter,
    sea_orm::{ConnectionTrait, QueryFilter, entity::prelude::*},
    serde_json::{Value, json},
    testing::TestDatabase,
};

mod author {
    use super::*;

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
        fn to() -> RelationDef {
            Relation::Books.def()
        }
    }
    impl ActiveModelBehavior for ActiveModel {}
}

mod book {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "books")]
    #[admin(name = "Book", slug = "books")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[admin(max_length = 80)]
        pub title: String,
        #[admin(fk = "authors")]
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
        fn to() -> RelationDef {
            Relation::Author.def()
        }
    }
    impl ActiveModelBehavior for ActiveModel {}
}

fn obj(v: Value) -> caravel_orm::JsonMap {
    v.as_object().unwrap().clone()
}

async fn setup(on_delete: &str) -> (TestDatabase, SeaAdapter<author::Model>, SeaAdapter<book::Model>) {
    let t = TestDatabase::new().await;
    let pk = if t.is_postgres() { "SERIAL PRIMARY KEY" } else { "INTEGER PRIMARY KEY AUTOINCREMENT" };
    for sql in [
        format!("CREATE TABLE authors (id {pk}, name VARCHAR(50) NOT NULL UNIQUE)"),
        format!(
            "CREATE TABLE books (id {pk}, title VARCHAR(80) NOT NULL, \
             author_id INTEGER NOT NULL REFERENCES authors(id) {on_delete})"
        ),
    ] {
        t.db.execute_unprepared(&sql).await.unwrap();
    }
    let (authors, books) = (SeaAdapter::new(t.db.clone()), SeaAdapter::new(t.db.clone()));
    (t, authors, books)
}

fn message(e: AdapterError) -> String {
    match e {
        AdapterError::Validation(v) => v.get("__all__").expect("non-field error").join(" "),
        other => panic!("expected a validation error, got {other:?}"),
    }
}

#[tokio::test]
async fn unique_violation_on_create_and_update() {
    let (_db, authors, _books) = setup("").await;
    authors.create(&RowCaller::anonymous(), obj(json!({"name": "Ada"}))).await.unwrap();
    let grace = authors.create(&RowCaller::anonymous(), obj(json!({"name": "Grace"}))).await.unwrap();

    let e = authors.create(&RowCaller::anonymous(), obj(json!({"name": "Ada"}))).await.unwrap_err();
    assert_eq!(message(e), "A record with the same unique value already exists.");

    let e = authors
        .update(
            &RowCaller::anonymous(),
            grace["id"].as_i64().unwrap(),
            obj(json!({"name": "Ada"})),
            true,
            Some(&etag(&grace)),
        )
        .await
        .unwrap_err();
    assert!(message(e).contains("unique"));
    assert_eq!(
        authors.get(&RowCaller::anonymous(), grace["id"].as_i64().unwrap()).await.unwrap()["name"],
        "Grace",
        "nothing changed"
    );
}

#[tokio::test]
async fn foreign_key_violations_in_both_directions() {
    for on_delete in ["", "ON DELETE RESTRICT"] {
        foreign_keys(on_delete).await;
    }
}

#[tokio::test]
async fn schema_check_verifies_declared_foreign_keys() {
    let (t, _authors, _books) = setup("ON DELETE RESTRICT").await;
    assert!(caravel_orm::check_schema::<book::Model>(&t.db).await.unwrap().is_empty());
    t.db.execute_unprepared("DROP TABLE books").await.unwrap();
    t.db.execute_unprepared(
        "CREATE TABLE books (id INTEGER PRIMARY KEY, title VARCHAR(80) NOT NULL, author_id INTEGER NOT NULL)",
    )
    .await
    .unwrap();
    let problems = caravel_orm::check_schema::<book::Model>(&t.db).await.unwrap();
    assert!(problems.iter().any(|p| p.contains("expected foreign key to authors.id")), "{problems:?}");
    t.db.execute_unprepared("DROP TABLE books").await.unwrap();
    t.db.execute_unprepared("CREATE TABLE books (id INTEGER PRIMARY KEY, title VARCHAR(80) NOT NULL, author_id INTEGER NOT NULL REFERENCES books(id))").await.unwrap();
    let problems = caravel_orm::check_schema::<book::Model>(&t.db).await.unwrap();
    assert!(problems.iter().any(|p| p.contains("expected foreign key to authors.id")), "{problems:?}");
}

#[tokio::test]
async fn declared_relations_load_both_directions_and_keep_fk_writable() {
    let (t, authors, books) = setup("ON DELETE RESTRICT").await;
    let ada = authors.create(&RowCaller::anonymous(), obj(json!({"name": "Ada"}))).await.unwrap();
    let grace = authors.create(&RowCaller::anonymous(), obj(json!({"name": "Grace"}))).await.unwrap();
    let ada_id = ada["id"].as_i64().unwrap();
    let grace_id = grace["id"].as_i64().unwrap();
    let first = books
        .create(&RowCaller::anonymous(), obj(json!({"title": "First", "author_id": ada_id})))
        .await
        .unwrap();
    books
        .create(&RowCaller::anonymous(), obj(json!({"title": "Second", "author_id": ada_id})))
        .await
        .unwrap();
    let book_id = first["id"].as_i64().unwrap();

    let book = book::Entity::find().filter(book::Column::Id.eq(book_id)).one(&t.db).await.unwrap().unwrap();
    let parent = book.find_related(author::Entity).one(&t.db).await.unwrap().unwrap();
    assert_eq!(parent.name, "Ada");

    let children = author::Entity::find()
        .filter(author::Column::Id.eq(ada_id))
        .one(&t.db)
        .await
        .unwrap()
        .unwrap()
        .find_related(book::Entity)
        .all(&t.db)
        .await
        .unwrap();
    assert_eq!(children.len(), 2);

    let joined = book::Entity::find()
        .filter(book::Column::Id.eq(book_id))
        .find_also_related(author::Entity)
        .one(&t.db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(joined.1.unwrap().name, "Ada");

    let moved = books
        .update(
            &RowCaller::anonymous(),
            book_id,
            obj(json!({"author_id": grace_id})),
            true,
            Some(&etag(&first)),
        )
        .await
        .unwrap();
    assert_eq!(moved["author_id"], grace_id);
    assert_eq!(
        book::Entity::find()
            .filter(book::Column::Id.eq(book_id))
            .one(&t.db)
            .await
            .unwrap()
            .unwrap()
            .find_related(author::Entity)
            .one(&t.db)
            .await
            .unwrap()
            .unwrap()
            .name,
        "Grace"
    );

    // Unknown relations and forged field names are still rejected by the normal allowlist.
    assert!(matches!(
        books
            .create(
                &RowCaller::anonymous(),
                obj(json!({"title": "Bad", "author_id": ada_id, "author": {"id": ada_id}}))
            )
            .await,
        Err(AdapterError::Validation(_))
    ));
}

/// `RESTRICT` makes SQLite report extended code 1811 instead of 787; both must be 422s.
async fn foreign_keys(on_delete: &str) {
    let (_db, authors, books) = setup(on_delete).await;
    let ada = authors.create(&RowCaller::anonymous(), obj(json!({"name": "Ada"}))).await.unwrap();
    let author_id = ada["id"].as_i64().unwrap();

    // Pointing at a parent that does not exist.
    let e = books
        .create(&RowCaller::anonymous(), obj(json!({"title": "Orphan", "author_id": 99})))
        .await
        .unwrap_err();
    assert_eq!(message(e), "A related record does not exist.");

    // (A failed insert may still consume a sequence value on PostgreSQL, so never assume ids.)
    let book = books
        .create(&RowCaller::anonymous(), obj(json!({"title": "Notes", "author_id": author_id})))
        .await
        .unwrap();
    let book_id = book["id"].as_i64().unwrap();
    let e = books
        .update(&RowCaller::anonymous(), book_id, obj(json!({"author_id": 99})), true, Some(&etag(&book)))
        .await
        .unwrap_err();
    assert_eq!(message(e), "A related record does not exist.");

    // Deleting a parent that is still referenced.
    let e = authors.delete(&RowCaller::anonymous(), author_id, None).await.unwrap_err();
    assert!(message(e).contains("still referenced"));
    assert_eq!(authors.get(&RowCaller::anonymous(), author_id).await.unwrap()["name"], "Ada");

    // Once the child is gone the parent can go too.
    books.delete(&RowCaller::anonymous(), book_id, None).await.unwrap();
    authors.delete(&RowCaller::anonymous(), author_id, None).await.unwrap();
}

#[tokio::test]
async fn check_constraints_and_triggers_are_compared_with_the_known_ones() {
    use caravel_orm::{TableRuleKind, check_table_rules, inspect_table_rules};
    let (t, _authors, _books) = setup("ON DELETE RESTRICT").await;
    let none: Vec<String> = vec![];
    // Foreign keys, primary keys and NOT NULL are `check_schema`'s business (PostgreSQL enforces some by triggers).
    assert_eq!(check_table_rules::<book::Model>(&t.db, &[]).await.unwrap(), none);

    t.db.execute_unprepared("DROP TABLE books").await.unwrap();
    t.db.execute_unprepared(
        "CREATE TABLE books (id INTEGER PRIMARY KEY, \
         title VARCHAR(80) NOT NULL CONSTRAINT title_given CHECK (title <> 'CHECK (x)'), \
         author_id INTEGER NOT NULL REFERENCES authors(id), CHECK (author_id > (1 - 1)))",
    )
    .await
    .unwrap();
    let trigger = if t.is_postgres() {
        "CREATE FUNCTION keep() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'; \
         CREATE TRIGGER books_touch BEFORE UPDATE ON books FOR EACH ROW EXECUTE FUNCTION keep()"
    } else {
        "CREATE TRIGGER books_touch AFTER UPDATE ON books BEGIN SELECT 1; END"
    };
    t.db.execute_unprepared(trigger).await.unwrap();

    let rules = inspect_table_rules(&t.db, "books").await.unwrap();
    let kinds: Vec<_> = rules.iter().map(|r| r.kind).collect();
    assert_eq!(kinds, [TableRuleKind::Check, TableRuleKind::Check, TableRuleKind::Trigger]);
    assert!(rules.iter().any(|r| r.definition.contains("author_id >")), "{rules:?}");

    let problems = check_table_rules::<book::Model>(&t.db, &[]).await.unwrap();
    assert_eq!(problems.len(), 3, "{problems:?}");
    // PostgreSQL names the unnamed one itself; SQLite cannot, so it stays a problem there.
    let known = ["title_given", "books_touch", "books_author_id_check"];
    let problems = check_table_rules::<book::Model>(&t.db, &known).await.unwrap();
    if t.is_postgres() {
        assert_eq!(problems, none);
    } else {
        assert_eq!(
            problems,
            [
                "Book: CHECK constraint without a name: author_id > (1 - 1)",
                "Book: expected a CHECK constraint or trigger named 'books_author_id_check'",
            ]
        );
    }
    // The other table is not affected, and a rule that has gone missing is noticed.
    assert_eq!(
        check_table_rules::<author::Model>(&t.db, &["gone"]).await.unwrap(),
        ["Author: expected a CHECK constraint or trigger named 'gone'"]
    );
    t.db.execute_unprepared("DROP TABLE books").await.unwrap();
    assert!(check_table_rules::<book::Model>(&t.db, &[]).await.unwrap()[0].contains("does not exist"));
}
