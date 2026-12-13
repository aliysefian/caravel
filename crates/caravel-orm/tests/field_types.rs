use caravel_orm::{
    AdapterError, AdminModel, FieldKind, ModelAdapter, RowCaller, SeaAdapter, check_schema,
    sea_orm::{ConnectionTrait, entity::prelude::*},
    serde_json::{Value, json},
    testing::TestDatabase,
};

mod event {
    use super::*;

    #[derive(
        Clone, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum, serde::Serialize, serde::Deserialize,
    )]
    #[sea_orm(rs_type = "String", db_type = "String(StringLen::N(16))")]
    #[serde(rename_all = "snake_case")]
    pub enum Status {
        #[sea_orm(string_value = "draft")]
        Draft,
        #[sea_orm(string_value = "published")]
        Published,
    }

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "field_type_events")]
    #[admin(name = "Event", slug = "events")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: Uuid,
        #[admin(filterable)]
        pub event_date: Date,
        #[admin(filterable)]
        pub event_time: ChronoTime,
        #[admin(filterable)]
        pub occurred_at: DateTimeUtc,
        #[sea_orm(column_type = "Decimal(Some((10, 2)))")]
        #[admin(max_digits = 10, decimal_places = 2, filterable)]
        pub amount: Decimal,
        #[admin(choices = "draft:Draft,published:Published", filterable)]
        pub status: Status,
        pub metadata: Json,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

fn obj(value: Value) -> caravel_orm::JsonMap {
    value.as_object().unwrap().clone()
}

async fn setup() -> (TestDatabase, SeaAdapter<event::Model>) {
    let test = TestDatabase::new().await;
    let sql = if test.is_postgres() {
        "CREATE TABLE field_type_events (\
            id UUID PRIMARY KEY, event_date DATE NOT NULL, event_time TIME NOT NULL, occurred_at TIMESTAMPTZ NOT NULL, \
            amount NUMERIC(10, 2) NOT NULL, status VARCHAR(16) NOT NULL, metadata JSONB NOT NULL)"
    } else {
        "CREATE TABLE field_type_events (\
            id BLOB PRIMARY KEY, event_date DATE NOT NULL, event_time TIME NOT NULL, occurred_at TIMESTAMP NOT NULL, \
            amount DECIMAL(10, 2) NOT NULL, status VARCHAR(16) NOT NULL, metadata TEXT NOT NULL)"
    };
    test.db.execute_unprepared(sql).await.unwrap();
    let adapter = SeaAdapter::new(test.db.clone());
    (test, adapter)
}

#[test]
fn metadata_describes_extended_types() {
    let meta = &event::Model::META;
    assert_eq!(meta.primary_key().kind, FieldKind::Uuid);
    assert!(meta.primary_key().auto);
    assert_eq!(meta.field("event_date").unwrap().kind, FieldKind::Date);
    assert_eq!(meta.field("event_time").unwrap().kind, FieldKind::Time);
    assert_eq!(meta.field("occurred_at").unwrap().kind, FieldKind::DateTime);
    let amount = meta.field("amount").unwrap();
    assert_eq!(
        (amount.kind, amount.max_digits, amount.decimal_places),
        (FieldKind::Decimal, Some(10), Some(2))
    );
    let status = meta.field("status").unwrap();
    assert_eq!(status.kind, FieldKind::Enum);
    assert_eq!(status.choices.iter().map(|choice| choice.value).collect::<Vec<_>>(), ["draft", "published"]);
    assert_eq!(meta.field("metadata").unwrap().kind, FieldKind::Json);
}

#[tokio::test]
async fn extended_types_crud_roundtrip_and_validate() {
    let (_test, adapter) = setup().await;
    let created = adapter
        .create(
            &RowCaller::anonymous(),
            obj(json!({
                "event_date": "2026-12-11",
                "event_time": "08:30:15",
                "occurred_at": "2026-12-11T08:30:00Z",
                "amount": "1234.50",
                "status": "draft",
                "metadata": {"source": "test", "attempt": 1}
            })),
        )
        .await
        .unwrap();

    let id = created["id"].as_str().unwrap();
    assert!(Uuid::parse_str(id).is_ok());
    assert_eq!(created["amount"], "1234.5");
    assert_eq!(created["status"], "draft");
    assert_eq!(created["metadata"]["source"], "test");
    assert_eq!(adapter.get(&RowCaller::anonymous(), id).await.unwrap(), created);

    let updated = adapter
        .update(
            &RowCaller::anonymous(),
            id,
            obj(json!({"amount": "10.25", "status": "published"})),
            true,
            None,
        )
        .await
        .unwrap();
    assert_eq!(updated["amount"], "10.25");
    assert_eq!(updated["status"], "published");

    for (field, bad) in [
        ("event_date", json!({"event_date": "11/12/2026"})),
        ("event_time", json!({"event_time": "25:61:00"})),
        ("occurred_at", json!({"occurred_at": "2026-12-11 08:30"})),
        ("amount", json!({"amount": "123456789.99"})),
        ("status", json!({"status": "hidden"})),
    ] {
        let error = adapter.update(&RowCaller::anonymous(), id, obj(bad), true, None).await.unwrap_err();
        match error {
            AdapterError::Validation(errors) => assert!(errors.get(field).is_some(), "{field}"),
            other => panic!("expected validation error for {field}, got {other:?}"),
        }
    }

    adapter.delete(&RowCaller::anonymous(), id, None).await.unwrap();
    assert!(matches!(
        ModelAdapter::get(&adapter, &RowCaller::anonymous(), id).await,
        Err(AdapterError::NotFound)
    ));
}

#[tokio::test]
async fn extended_type_schema_check_accepts_both_backends() {
    let (test, _adapter) = setup().await;
    assert_eq!(check_schema::<event::Model>(&test.db).await.unwrap(), Vec::<String>::new());
}
