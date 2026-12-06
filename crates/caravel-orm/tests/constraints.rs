//! Constraint failures caused by client data are 422s with a readable message, never 500s.

use caravel_core::etag;
use caravel_orm::{
    AdapterError, AdminModel, ModelAdapter, SeaAdapter,
    sea_orm::{ConnectionTrait, entity::prelude::*},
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
    pub enum Relation {}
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
        pub author_id: i32,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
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
    authors.create(obj(json!({"name": "Ada"}))).await.unwrap();
    let grace = authors.create(obj(json!({"name": "Grace"}))).await.unwrap();

    let e = authors.create(obj(json!({"name": "Ada"}))).await.unwrap_err();
    assert_eq!(message(e), "A record with the same unique value already exists.");

    let e = authors
        .update(grace["id"].as_i64().unwrap(), obj(json!({"name": "Ada"})), true, Some(&etag(&grace)))
        .await
        .unwrap_err();
    assert!(message(e).contains("unique"));
    assert_eq!(authors.get(grace["id"].as_i64().unwrap()).await.unwrap()["name"], "Grace", "nothing changed");
}

#[tokio::test]
async fn foreign_key_violations_in_both_directions() {
    for on_delete in ["", "ON DELETE RESTRICT"] {
        foreign_keys(on_delete).await;
    }
}

/// `RESTRICT` makes SQLite report extended code 1811 instead of 787; both must be 422s.
async fn foreign_keys(on_delete: &str) {
    let (_db, authors, books) = setup(on_delete).await;
    let ada = authors.create(obj(json!({"name": "Ada"}))).await.unwrap();
    let author_id = ada["id"].as_i64().unwrap();

    // Pointing at a parent that does not exist.
    let e = books.create(obj(json!({"title": "Orphan", "author_id": 99}))).await.unwrap_err();
    assert_eq!(message(e), "A related record does not exist.");

    // (A failed insert may still consume a sequence value on PostgreSQL, so never assume ids.)
    let book = books.create(obj(json!({"title": "Notes", "author_id": author_id}))).await.unwrap();
    let book_id = book["id"].as_i64().unwrap();
    let e = books.update(book_id, obj(json!({"author_id": 99})), true, Some(&etag(&book))).await.unwrap_err();
    assert_eq!(message(e), "A related record does not exist.");

    // Deleting a parent that is still referenced.
    let e = authors.delete(author_id, None).await.unwrap_err();
    assert!(message(e).contains("still referenced"));
    assert_eq!(authors.get(author_id).await.unwrap()["name"], "Ada");

    // Once the child is gone the parent can go too.
    books.delete(book_id, None).await.unwrap();
    authors.delete(author_id, None).await.unwrap();
}
