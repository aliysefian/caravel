use caravel_orm::{
    AdapterError, AdminModel, ModelAdapter, RowCaller, SeaAdapter, ValidationErrors,
    sea_orm::{ConnectionTrait, entity::prelude::*},
    serde_json::{Value, json},
    testing::TestDatabase,
};

mod widget {
    use super::*;

    fn validate_slug(value: &String) -> Result<(), &'static str> {
        if value == "admin" { Err("This slug is reserved.") } else { Ok(()) }
    }

    fn clean_widget(values: &caravel_orm::JsonMap, errors: &mut ValidationErrors) {
        if values.get("slug") == Some(&json!("lucky")) && values.get("rank") == Some(&json!(7)) {
            errors.add(ValidationErrors::NON_FIELD, "The lucky slug may not use rank seven.");
        }
    }

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "validator_widgets")]
    #[admin(name = "Widget", slug = "widgets", unique_together = "category,serial", clean = "clean_widget")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[admin(max_length = 30, pattern = "^[a-z][a-z0-9_]+$", validator = "validate_slug", unique)]
        pub slug: String,
        #[admin(min = 1, max = 10)]
        pub rank: i32,
        #[admin(max_length = 20)]
        pub category: String,
        #[admin(max_length = 20)]
        pub serial: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

fn obj(value: Value) -> caravel_orm::JsonMap {
    value.as_object().unwrap().clone()
}

async fn setup() -> (TestDatabase, SeaAdapter<widget::Model>) {
    let test = TestDatabase::new().await;
    let pk = if test.is_postgres() { "SERIAL PRIMARY KEY" } else { "INTEGER PRIMARY KEY AUTOINCREMENT" };
    test.db
        .execute_unprepared(&format!(
            "CREATE TABLE validator_widgets (\
             id {pk}, slug VARCHAR(30) NOT NULL UNIQUE, rank INTEGER NOT NULL, \
             category VARCHAR(20) NOT NULL, serial VARCHAR(20) NOT NULL, \
             UNIQUE(category, serial))"
        ))
        .await
        .unwrap();
    let adapter = SeaAdapter::new(test.db.clone());
    (test, adapter)
}

fn payload(slug: &str, rank: i32, category: &str, serial: &str) -> caravel_orm::JsonMap {
    obj(json!({"slug": slug, "rank": rank, "category": category, "serial": serial}))
}

fn validation(error: AdapterError) -> ValidationErrors {
    match error {
        AdapterError::Validation(errors) => errors,
        other => panic!("expected validation error, got {other:?}"),
    }
}

#[test]
fn metadata_exposes_declarative_rules() {
    let slug = widget::Model::META.field("slug").unwrap();
    assert_eq!(slug.pattern, Some("^[a-z][a-z0-9_]+$"));
    assert!(slug.unique);
    let rank = widget::Model::META.field("rank").unwrap();
    assert_eq!((rank.min_value, rank.max_value), (Some("1"), Some("10")));
}

#[tokio::test]
async fn declarative_custom_and_model_validation_are_field_keyed() {
    let (_test, adapter) = setup().await;
    for (input, field, message) in [
        (payload("BAD-SLUG", 5, "a", "1"), "slug", "required format"),
        (payload("valid", 0, "a", "1"), "rank", "greater than or equal"),
        (payload("admin", 5, "a", "1"), "slug", "reserved"),
        (payload("lucky", 7, "a", "1"), ValidationErrors::NON_FIELD, "lucky slug"),
    ] {
        let errors = validation(adapter.create(&RowCaller::anonymous(), input).await.unwrap_err());
        assert!(errors.get(field).unwrap().iter().any(|item| item.contains(message)), "{errors:?}");
    }
    assert_eq!(adapter.list(&RowCaller::anonymous(), &Default::default()).await.unwrap().total, 0);
}

#[tokio::test]
async fn uniqueness_is_checked_before_create_and_update() {
    let (_test, adapter) = setup().await;
    let first = adapter.create(&RowCaller::anonymous(), payload("first", 2, "group", "one")).await.unwrap();
    let second = adapter.create(&RowCaller::anonymous(), payload("second", 3, "group", "two")).await.unwrap();

    let errors = validation(
        adapter.create(&RowCaller::anonymous(), payload("first", 4, "other", "three")).await.unwrap_err(),
    );
    assert!(errors.get("slug").unwrap()[0].contains("already exists"));

    let errors = validation(
        adapter.create(&RowCaller::anonymous(), payload("third", 4, "group", "one")).await.unwrap_err(),
    );
    assert!(errors.get(ValidationErrors::NON_FIELD).unwrap()[0].contains("category, serial"));

    let second_id = second["id"].as_i64().unwrap();
    adapter.update(&RowCaller::anonymous(), second_id, obj(json!({"rank": 4})), true, None).await.unwrap();
    let errors = validation(
        adapter
            .update(&RowCaller::anonymous(), second_id, obj(json!({"slug": "first"})), true, None)
            .await
            .unwrap_err(),
    );
    assert!(errors.get("slug").is_some());
    assert_eq!(adapter.get(&RowCaller::anonymous(), second_id).await.unwrap()["slug"], "second");
    assert_eq!(
        adapter.get(&RowCaller::anonymous(), first["id"].as_i64().unwrap()).await.unwrap()["slug"],
        "first"
    );
}
