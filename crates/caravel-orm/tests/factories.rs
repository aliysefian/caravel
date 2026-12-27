//! `caravel_orm::testing::Factory` on whichever backend `TestDatabase` selects.

mod common;

use caravel_orm::AdapterError;
use caravel_orm::sea_orm::{ActiveValue::Set, EntityTrait, TransactionTrait, prelude::Uuid};
use caravel_orm::testing::Factory;
use common::{author, book, count, gadget, setup};

fn authors() -> Factory<author::Model> {
    Factory::new(|n| author::ActiveModel { name: Set(format!("Author {n}")), ..Default::default() })
}

/// `author_id` has no default: every test says whose book it is.
fn books() -> Factory<book::Model> {
    Factory::new(|n| book::ActiveModel {
        title: Set(format!("Book {n}")),
        pages: Set(Some(100)),
        ..Default::default()
    })
}

fn gadgets() -> Factory<gadget::Model> {
    Factory::new(|n| gadget::ActiveModel { name: Set(format!("Gadget {n}")), ..Default::default() })
}

fn refused(error: AdapterError, field: &str) -> String {
    match error {
        AdapterError::Validation(errors) => {
            errors.get(field).unwrap_or_else(|| panic!("no error for {field}: {errors:?}")).join(" ")
        }
        other => panic!("expected a validation error, got {other:?}"),
    }
}

#[tokio::test]
async fn defaults_overrides_and_foreign_keys() {
    let t = setup().await;
    let (authors, books) = (authors(), books());
    let first = authors.create(&t.db).await.unwrap();
    let ada = authors.create_with(&t.db, |a| a.name = Set("Ada".into())).await.unwrap();
    assert_eq!((first.name.as_str(), ada.name.as_str()), ("Author 1", "Ada"));

    let b = books.create_with(&t.db, |b| b.author_id = Set(ada.id)).await.unwrap();
    assert_eq!((b.title.as_str(), b.author_id, b.pages), ("Book 1", ada.id, Some(100)));
    let stored = book::Entity::find_by_id(b.id).one(&t.db).await.unwrap().unwrap();
    assert_eq!(stored, b, "the returned value is the stored row");

    let e = books.create_with(&t.db, |b| b.author_id = Set(987_654)).await.unwrap_err();
    assert_eq!(refused(e, "__all__"), "A related record does not exist.");
    assert_eq!(count::<author::Entity>(&t.db).await, 2, "no row is created implicitly");
}

#[tokio::test]
async fn the_sequence_belongs_to_the_factory_and_counts_every_row_built() {
    let t = setup().await;
    let (a, b) = (authors(), authors());
    assert_eq!(a.create(&t.db).await.unwrap().name, "Author 1");
    // Skipping one is visible in the next name, whatever the override did to the skipped one.
    a.create_with(&t.db, |a| a.name = Set("custom".into())).await.unwrap();
    assert_eq!(a.create(&t.db).await.unwrap().name, "Author 3");
    // A second factory starts over, so on the same database its first row is a duplicate.
    let e = b.create(&t.db).await.unwrap_err();
    assert_eq!(refused(e, "name"), "A record with this value already exists.");
    assert_eq!(b.build(|_| {}).name, Set("Author 2".to_owned()), "build() writes nothing");
    assert_eq!(count::<author::Entity>(&t.db).await, 3);
}

#[tokio::test]
async fn many_rows_keep_their_order_and_stop_at_the_first_error() {
    let t = setup().await;
    let (authors, books) = (authors(), books());
    let ada = authors.create(&t.db).await.unwrap();
    let rows = books
        .create_many(&t.db, 40, |i, b| {
            b.author_id = Set(ada.id);
            b.pages = Set(Some(i as i32 + 1));
        })
        .await
        .unwrap();
    assert!(rows.iter().enumerate().all(|(i, b)| b.pages == Some(i as i32 + 1)));
    assert!(rows.is_sorted_by_key(|b| b.id));
    assert_eq!((rows[0].title.as_str(), rows[39].title.as_str()), ("Book 1", "Book 40"));

    let taken = |i: usize, a: &mut author::ActiveModel| {
        if i == 2 {
            a.name = Set("Author 1".into());
        }
    };
    assert!(authors.create_many(&t.db, 4, taken).await.is_err());
    assert_eq!(count::<author::Entity>(&t.db).await, 3, "rows before the error stay");

    let txn = t.db.begin().await.unwrap();
    assert!(authors.create_many(&txn, 4, taken).await.is_err());
    txn.rollback().await.unwrap();
    assert_eq!(count::<author::Entity>(&t.db).await, 3, "a transaction makes it all or nothing");
}

#[tokio::test]
async fn uuid_keys_are_reproducible_and_can_be_chosen() {
    let t = setup().await;
    let gadgets = gadgets();
    let rows = gadgets.create_many(&t.db, 2, |_, _| {}).await.unwrap();
    assert_eq!(rows[0].id.to_string(), "00000000-0000-0000-0000-000000000001");
    assert_eq!(rows[1].id.to_string(), "00000000-0000-0000-0000-000000000002");
    let id = Uuid::from_u128(0xabc << 64);
    assert_eq!(gadgets.create_with(&t.db, |g| g.id = Set(id)).await.unwrap().id, id);
    let stored = gadget::Entity::find_by_id(id).one(&t.db).await.unwrap().unwrap();
    assert_eq!(stored.name, "Gadget 3");
}

#[tokio::test]
async fn validation_is_the_default_and_skipping_it_is_explicit() {
    let t = setup().await;
    let (authors, books) = (authors(), books());
    let ada = authors.create(&t.db).await.unwrap();

    let e = books.create(&t.db).await.unwrap_err();
    assert_eq!(refused(e, "author_id"), "This field is required.");
    let bad = |b: &mut book::ActiveModel| {
        b.author_id = Set(ada.id);
        b.title = Set("  ".into());
        b.pages = Set(Some(0));
        b.origin = Set(Some("import".into())); // read-only for clients, not for Rust code
    };
    let e = books.create_with(&t.db, bad).await.unwrap_err();
    assert_eq!(refused(e, "title"), "This field may not be blank.");
    let e = books.create_with(&t.db, bad).await.unwrap_err();
    assert_eq!(refused(e, "pages"), "Ensure this value is greater than or equal to 1.");
    assert_eq!(count::<book::Entity>(&t.db).await, 0);

    let b = books.create_unvalidated(&t.db, bad).await.unwrap();
    assert_eq!((b.title.as_str(), b.pages, b.origin.as_deref()), ("  ", Some(0), Some("import")));

    // The database keeps its say even then: NOT NULL, UNIQUE and foreign keys.
    assert!(matches!(books.create_unvalidated(&t.db, |_| {}).await, Err(AdapterError::Internal(_))));
    let e = authors.create_unvalidated(&t.db, |a| a.name = Set("Author 1".into())).await.unwrap_err();
    assert_eq!(refused(e, "__all__"), "A record with the same unique value already exists.");
    let e = books.create_unvalidated(&t.db, |b| b.author_id = Set(987_654)).await.unwrap_err();
    assert_eq!(refused(e, "__all__"), "A related record does not exist.");
}

#[tokio::test]
async fn an_explicit_id_does_not_break_the_next_ordinary_insert() {
    let t = setup().await;
    let authors = authors();
    // On PostgreSQL the sequence would hand out 1, 2, 3 and collide with the explicit rows.
    for id in 1..=3 {
        authors.create_with(&t.db, |a| a.id = Set(id)).await.unwrap();
    }
    assert_eq!(authors.create(&t.db).await.unwrap().id, 4);
    // An id below the sequence, or below 1, must not move it backwards.
    authors.create_with(&t.db, |a| a.id = Set(-7)).await.unwrap();
    assert_eq!(authors.create(&t.db).await.unwrap().id, 5);
    author::Entity::delete_many().exec(&t.db).await.unwrap();
    authors.create_with(&t.db, |a| a.id = Set(2)).await.unwrap();
    assert_eq!(authors.create(&t.db).await.unwrap().id, 6);
}

#[tokio::test]
async fn a_sequence_with_a_later_start_is_left_alone() {
    let t = setup().await;
    if !t.is_postgres() {
        return; // sequences are a PostgreSQL concept
    }
    use caravel_orm::sea_orm::ConnectionTrait;
    t.db.execute_unprepared("ALTER SEQUENCE authors_id_seq RESTART WITH 1000").await.unwrap();
    let authors = authors();
    authors.create_with(&t.db, |a| a.id = Set(5)).await.unwrap();
    assert_eq!(authors.create(&t.db).await.unwrap().id, 1000);
}
