//! `caravel_orm::testing::Fixtures` on whichever backend `TestDatabase` selects.

mod common;

use caravel_orm::sea_orm::{ActiveValue::Set, EntityTrait, QueryOrder};
use caravel_orm::serde_json::{Value, json};
use caravel_orm::testing::{Factory, FixtureError, Fixtures, MAX_FIXTURE_BYTES, TestDatabase};
use common::{author, book, count, gadget, setup, setup_with};

fn library() -> Fixtures {
    Fixtures::new()
        .register::<author::Model>()
        .and_then(Fixtures::register::<book::Model>)
        .and_then(Fixtures::register::<gadget::Model>)
        .unwrap()
}

fn author(pk: impl Into<Value>, name: &str) -> Value {
    json!({"model": "authors", "pk": pk.into(), "fields": {"name": name}})
}

async fn assert_empty(t: &TestDatabase) {
    assert_eq!(count::<author::Entity>(&t.db).await, 0);
    assert_eq!(count::<book::Entity>(&t.db).await, 0);
    assert_eq!(count::<gadget::Entity>(&t.db).await, 0);
}

/// Load `entry` after a valid one, check that it is refused as entry 1, and return the message.
async fn refused(t: &TestDatabase, entry: Value) -> String {
    let e = library().load_str(&t.db, &json!([author(1, "Ada"), entry]).to_string()).await.unwrap_err();
    let index = match &e {
        FixtureError::Malformed { index, .. }
        | FixtureError::UnknownModel { index, .. }
        | FixtureError::Invalid { index, .. }
        | FixtureError::Refused { index, .. } => *index,
        other => panic!("not an entry error: {other:?}"),
    };
    assert_eq!(index, 1, "{e}");
    assert!(e.to_string().starts_with("fixture entry 1"), "{e}");
    assert_empty(t).await;
    e.to_string()
}

#[tokio::test]
async fn loads_every_model_in_file_order_from_a_file() {
    let t = setup().await;
    let file = TempFile::new(
        json!([
            author(7, "Ada"),
            {"model": "books", "pk": 5_000_000_000_i64,
             "fields": {"title": "Notes", "author_id": 7, "pages": 3, "extra": {"tags": ["a", {"b": null}]}}},
            {"model": "gadgets", "pk": "6f1cf4e2-6c0f-4f0e-9d0c-0d6f3d2f8a11", "fields": {"name": "Engine"}},
            author(3, "Grace"),
        ])
        .to_string()
        .as_bytes(),
    );
    assert_eq!(library().load_file(&t.db, &file.0).await.unwrap(), 4);

    let names: Vec<_> = author::Entity::find()
        .order_by_asc(author::Column::Id)
        .all(&t.db)
        .await
        .unwrap()
        .into_iter()
        .map(|a| (a.id, a.name))
        .collect();
    assert_eq!(names, [(3, "Grace".to_owned()), (7, "Ada".to_owned())]);
    let b = book::Entity::find().one(&t.db).await.unwrap().unwrap();
    assert_eq!((b.id, b.author_id, b.pages, b.origin), (5_000_000_000, 7, Some(3), None));
    assert_eq!(b.extra, Some(json!({"tags": ["a", {"b": null}]})));
    let g = gadget::Entity::find().one(&t.db).await.unwrap().unwrap();
    assert_eq!(g.id.to_string(), "6f1cf4e2-6c0f-4f0e-9d0c-0d6f3d2f8a11");

    // The order of the file is the order of insertion: a reference cannot point forward.
    let t = setup().await;
    let e = refused(
        &t,
        json!({"model": "books", "pk": 1, "fields": {"title": "Notes", "author_id": 2, "pages": null}}),
    )
    .await;
    assert_eq!(e, "fixture entry 1 (books): A related record does not exist.");
    assert_eq!(library().load_str(&t.db, "[]").await.unwrap(), 0);
}

#[tokio::test]
async fn every_kind_of_bad_entry_is_named_and_leaves_nothing_behind() {
    let t = setup().await;
    let book = |fields: Value| json!({"model": "books", "pk": 1, "fields": fields});
    for (entry, message) in [
        (json!(3), "expected an object"),
        (json!({"pk": 1, "fields": {}}), "\"model\" must be a model slug"),
        (json!({"model": 1, "pk": 1, "fields": {}}), "\"model\" must be a model slug"),
        (json!({"model": "authors", "fields": {"name": "x"}}), "\"pk\" is required"),
        (json!({"model": "authors", "pk": 2}), "\"fields\" must be an object"),
        (json!({"model": "authors", "pk": 2, "fields": []}), "\"fields\" must be an object"),
        (
            json!({"model": "authors", "pk": 2, "fields": {"name": "x"}, "natural\n": 1}),
            "unknown key \"natural\\n\"",
        ),
        // Unknown models, including the ones a hostile file would aim at.
        (json!({"model": "admin_users", "pk": 1, "fields": {}}), "unknown model \"admin_users\""),
        (json!({"model": "authors; DROP TABLE authors", "pk": 1, "fields": {}}), "unknown model"),
        // Fields.
        (book(json!({"title": "x", "author_id": 1, "evil": 1})), "(books): evil: Unknown field."),
        (
            book(json!({"title": "x", "author_id": 1, "origin": "x"})),
            "(books): origin: This field is read-only.",
        ),
        (book(json!({"title": "x", "author_id": 1, "id": 9})), "(books): id: This field is read-only."),
        (book(json!({"title": "x"})), "(books): author_id: This field is required."),
        (
            book(json!({"title": 5, "author_id": "1"})),
            "author_id: Must be an integer.; title: Must be a string.",
        ),
        (book(json!({"title": "x", "author_id": 3_000_000_000_i64})), "(books): author_id: Invalid value."),
        (book(json!({"title": "x".repeat(81), "author_id": 1})), "no more than 80 characters"),
        (book(json!({"title": "x", "author_id": 1, "pages": 0})), "greater than or equal to 1"),
        // References and constraints.
        (book(json!({"title": "x", "author_id": 99})), "(books): A related record does not exist."),
        (book(json!({"title": "forbidden", "author_id": 1})), "(books): "),
        (author(2, "Ada"), "(authors): name: A record with this value already exists."),
        (author(1, "Grace"), "(authors): pk: A record with this primary key already exists."),
        // Primary keys.
        (author("2", "Grace"), "(authors): pk: Must be an integer."),
        (author(2.0, "Grace"), "(authors): pk: Must be an integer."),
        (author(Value::Null, "Grace"), "(authors): pk: Must be an integer."),
        (author(3_000_000_000_i64, "Grace"), "(authors): pk: Is out of range for this column."),
        (
            json!({"model": "gadgets", "pk": 1, "fields": {"name": "x"}}),
            "(gadgets): pk: Must be a valid UUID.",
        ),
        (json!({"model": "gadgets", "pk": "1 OR 1=1", "fields": {"name": "x"}}), "pk: Must be a valid UUID."),
    ] {
        let shown = refused(&t, entry.clone()).await;
        assert!(shown.contains(message), "{entry}: {shown}");
    }
    // The connection is usable afterwards, and the valid part still loads.
    assert_eq!(library().load_str(&t.db, &json!([author(1, "Ada")]).to_string()).await.unwrap(), 1);
}

#[tokio::test]
async fn loading_twice_fails_and_changes_nothing() {
    let t = setup().await;
    let file = json!([author(1, "Ada"), author(2, "Grace")]).to_string();
    library().load_str(&t.db, &file).await.unwrap();
    let e = library().load_str(&t.db, &file).await.unwrap_err();
    assert_eq!(
        e.to_string(),
        "fixture entry 0 (authors): pk: A record with this primary key already exists."
    );
    // The same when only a later entry collides: the first one is rolled back.
    let e = library().load_str(&t.db, &json!([author(3, "Mary"), author(2, "Hedy")]).to_string()).await;
    assert!(matches!(e, Err(FixtureError::Invalid { index: 1, model: "authors", .. })), "{e:?}");
    assert_eq!(count::<author::Entity>(&t.db).await, 2);
}

#[tokio::test]
async fn ordinary_inserts_continue_after_the_loaded_ids() {
    let t = setup().await;
    let entries = json!([
        author(1, "Ada"),
        author(12, "Grace"),
        author(4, "Mary"),
        {"model": "books", "pk": 1, "fields": {"title": "Notes", "author_id": 12}},
    ]);
    library().load_str(&t.db, &entries.to_string()).await.unwrap();
    let authors = Factory::<author::Model>::new(|n| author::ActiveModel {
        name: Set(format!("Author {n}")),
        ..Default::default()
    });
    assert_eq!(authors.create(&t.db).await.unwrap().id, 13);
    let books = Factory::<book::Model>::new(|n| book::ActiveModel {
        title: Set(format!("Book {n}")),
        author_id: Set(1),
        ..Default::default()
    });
    assert_eq!(books.create(&t.db).await.unwrap().id, 2, "identity columns too");
}

#[tokio::test]
async fn a_deferred_constraint_fails_the_commit_and_the_connection_survives() {
    let t = setup_with("DEFERRABLE INITIALLY DEFERRED").await;
    let entries = json!([
        author(1, "Ada"),
        {"model": "books", "pk": 1, "fields": {"title": "Notes", "author_id": 2}},
    ]);
    let e = library().load_str(&t.db, &entries.to_string()).await.unwrap_err();
    assert!(matches!(e, FixtureError::Database(_)), "{e:?}");
    assert_empty(&t).await;
    library().load_str(&t.db, &json!([author(1, "Ada")]).to_string()).await.unwrap();
    assert_eq!(count::<author::Entity>(&t.db).await, 1);
}

#[tokio::test]
async fn hostile_documents() {
    let t = setup().await;

    // SQL metacharacters are data.
    let evil = "'); DROP TABLE authors; -- \" $1 ?";
    library().load_str(&t.db, &json!([author(1, evil)]).to_string()).await.unwrap();
    assert_eq!(author::Entity::find().one(&t.db).await.unwrap().unwrap().name, evil);
    author::Entity::delete_many().exec(&t.db).await.unwrap();

    // Not JSON, not an array, too deep.
    let deep = format!("{}{}", "[".repeat(200_000), "]".repeat(200_000));
    let deep_field = format!(
        r#"[{{"model":"books","pk":1,"fields":{{"title":"x","author_id":1,"extra":{}{}}}}}]"#,
        "[".repeat(1000),
        "]".repeat(1000)
    );
    for bad in ["", "{", "[1,]", "NaN", deep.as_str(), deep_field.as_str()] {
        let e = library().load_str(&t.db, bad).await.unwrap_err();
        assert!(matches!(e, FixtureError::Json(_)), "{e}");
    }
    for bad in ["{}", "null", r#"{"model":"authors","pk":1,"fields":{"name":"x"}}"#] {
        assert!(matches!(library().load_str(&t.db, bad).await, Err(FixtureError::NotAnArray)), "{bad}");
    }

    // The limit is exact, and a file is not read past it whatever size it claims to have.
    let fits = json!([author(1, "Ada")]).to_string();
    let fits = format!("{fits}{}", " ".repeat(MAX_FIXTURE_BYTES - fits.len()));
    let e = library().load_str(&t.db, &format!("{fits} ")).await;
    assert!(matches!(e, Err(FixtureError::TooLarge)), "{e:?}");
    let file = TempFile::new(format!("{fits} ").as_bytes());
    let e = library().load_file(&t.db, &file.0).await;
    assert!(matches!(e, Err(FixtureError::TooLarge)), "{e:?}");
    #[cfg(unix)]
    assert!(matches!(library().load_file(&t.db, "/dev/zero").await, Err(FixtureError::TooLarge)));
    assert_empty(&t).await;
    let file = TempFile::new(fits.as_bytes());
    assert_eq!(library().load_file(&t.db, &file.0).await.unwrap(), 1);

    let file = TempFile::new(b"[{\"model\": \"authors\xff\"}]");
    assert!(matches!(library().load_file(&t.db, &file.0).await, Err(FixtureError::Json(_))));
    let e = library().load_file(&t.db, "/nonexistent/fixture.json").await.unwrap_err();
    assert!(e.to_string().starts_with("cannot read fixture /nonexistent/fixture.json: "), "{e}");
}

/// A model an application could write to get at the framework's accounts.
mod account {
    use caravel_orm::AdminModel;
    use caravel_orm::sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "Admin_Users")]
    #[admin(name = "Account", slug = "accounts")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[admin(max_length = 50)]
        pub username: String,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

#[test]
fn registration_is_explicit_unique_and_refuses_framework_tables() {
    let e = library().register::<author::Model>().err().unwrap();
    assert!(matches!(e, FixtureError::DuplicateModel("authors")), "{e:?}");
    let e = Fixtures::new().register::<account::Model>().err().unwrap();
    assert!(matches!(e, FixtureError::FrameworkTable { model: "accounts", .. }), "{e:?}");
}

struct TempFile(std::path::PathBuf);

impl TempFile {
    fn new(content: &[u8]) -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let name =
            format!("caravel_fixture_{}_{}.json", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, content).unwrap();
        Self(path)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
