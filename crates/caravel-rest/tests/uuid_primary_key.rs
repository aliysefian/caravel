mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode, header};
use caravel_orm::sea_orm::{ActiveValue::Set, ConnectionTrait, entity::prelude::*};
use caravel_rest::{ModelResource, Patch, RestConfig, RestRouter, Validate, ValidationErrors, ViewSet};
use common::{App, AuditLog, HeaderAuth, database};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

mod widget {
    use caravel_orm::AdminModel;
    use caravel_orm::sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "rest_uuid_widgets")]
    #[admin(name = "Widget", slug = "widgets")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: Uuid,
        #[admin(max_length = 50)]
        pub name: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct WidgetInput {
    name: String,
}

impl Validate for WidgetInput {
    fn validate(&self, _: &mut ValidationErrors) {}
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct WidgetPatch {
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    name: Patch<String>,
}

impl Validate for WidgetPatch {
    fn validate(&self, _: &mut ValidationErrors) {}
}

#[derive(Debug, Serialize, ToSchema)]
struct WidgetOut {
    #[schema(read_only, format = "uuid")]
    id: String,
    name: String,
}

struct WidgetResource;

#[caravel_rest::async_trait]
impl ModelResource for WidgetResource {
    type Model = widget::Model;
    type Active = widget::ActiveModel;
    type Pk = Uuid;
    type Create = WidgetInput;
    type Update = WidgetInput;
    type Patch = WidgetPatch;
    type Response = WidgetOut;

    fn to_response(&self, model: &widget::Model) -> WidgetOut {
        WidgetOut { id: model.id.to_string(), name: model.name.clone() }
    }

    fn create(&self, dto: WidgetInput) -> widget::ActiveModel {
        widget::ActiveModel { name: Set(dto.name), ..Default::default() }
    }

    fn update(&self, active: &mut widget::ActiveModel, dto: WidgetInput) {
        active.name = Set(dto.name);
    }

    fn patch(&self, active: &mut widget::ActiveModel, dto: WidgetPatch) {
        if let Some(name) = dto.name.value() {
            active.name = Set(name.clone());
        }
    }

    fn permission(&self, _: caravel_rest::Operation) -> &dyn caravel_rest::Permission {
        &caravel_rest::permission::IsAuthenticated
    }
}

async fn app() -> App {
    let test = database().await;
    let id = if test.is_postgres() { "UUID" } else { "BLOB" };
    test.db
        .execute_unprepared(&format!(
            "CREATE TABLE rest_uuid_widgets (id {id} PRIMARY KEY, name VARCHAR(50) NOT NULL)"
        ))
        .await
        .unwrap();
    let audit = AuditLog::default();
    let api = RestRouter::new()
        .viewset(ViewSet::new(WidgetResource, test.db.clone()))
        .build(&RestConfig::default(), Arc::new(HeaderAuth), Arc::new(audit.clone()))
        .unwrap();
    App::from_api(api, test, audit)
}

#[tokio::test]
async fn uuid_primary_key_crud_is_generated_and_routable() {
    let app = app().await;
    let created =
        app.send(Method::POST, "/api/v1/widgets", Some("alice"), Some(json!({"name": "first"})), &[]).await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let id = created.body["id"].as_str().unwrap();
    assert_eq!(Uuid::parse_str(id).unwrap().to_string(), id);
    let detail = format!("/api/v1/widgets/{id}");

    let read = app.get(&detail, Some("alice")).await;
    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(read.body, json!({"id": id, "name": "first"}));
    let etag = read.headers[header::ETAG].to_str().unwrap();

    let updated = app
        .send(Method::PATCH, &detail, Some("alice"), Some(json!({"name": "second"})), &[("if-match", etag)])
        .await;
    assert_eq!(updated.status, StatusCode::OK, "{:?}", updated.body);
    assert_eq!(updated.body["name"], "second");

    let current_etag = updated.headers[header::ETAG].to_str().unwrap();
    let deleted = app.send(Method::DELETE, &detail, Some("alice"), None, &[("if-match", current_etag)]).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert_eq!(app.get(&detail, Some("alice")).await.status, StatusCode::NOT_FOUND);
}
