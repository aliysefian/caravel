//! Explicit related-object expansion and scalar foreign-key writes.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use caravel_orm::sea_orm::ActiveValue::{Set, Unchanged};
use caravel_orm::sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, QueryFilter, Select,
};
use caravel_orm::testing::TestDatabase;
use caravel_rest::{
    Caller, Ctx, IncludeSet, IncludeSpec, ModelResource, Patch, RestConfig, RestError, RestRouter, Validate,
    ValidationErrors, ViewSet,
};
use common::{App, AuditLog, HeaderAuth};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;

mod category {
    use caravel_orm::AdminModel;
    use caravel_orm::sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "rest_related_categories")]
    #[admin(name = "Related category", slug = "related-categories")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[admin(max_length = 50)]
        pub owner: String,
        #[admin(max_length = 100)]
        pub name: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(has_many = "super::article::Entity")]
        Articles,
    }

    impl Related<super::article::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::Articles.def()
        }
    }

    impl ActiveModelBehavior for ActiveModel {}
}

mod article {
    use caravel_orm::AdminModel;
    use caravel_orm::sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, AdminModel)]
    #[sea_orm(table_name = "rest_related_articles")]
    #[admin(name = "Related article", slug = "related-articles")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[admin(max_length = 50)]
        pub owner: String,
        #[admin(max_length = 100)]
        pub title: String,
        #[admin(fk = "related-categories")]
        pub category_id: Option<i32>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::category::Entity",
            from = "Column::CategoryId",
            to = "super::category::Column::Id"
        )]
        Category,
    }

    impl Related<super::category::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::Category.def()
        }
    }

    impl ActiveModelBehavior for ActiveModel {}
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct ArticleCreate {
    title: String,
    #[serde(default)]
    category_id: Option<i32>,
}

impl Validate for ArticleCreate {
    fn validate(&self, errors: &mut ValidationErrors) {
        if self.title.trim().is_empty() {
            errors.add("title", "This field may not be blank.");
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct ArticleUpdate {
    title: String,
    category_id: Option<i32>,
}

impl Validate for ArticleUpdate {
    fn validate(&self, errors: &mut ValidationErrors) {
        if self.title.trim().is_empty() {
            errors.add("title", "This field may not be blank.");
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct ArticlePatch {
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    title: Patch<String>,
    #[serde(default)]
    #[schema(value_type = Option<i32>)]
    category_id: Patch<i32>,
}

impl Validate for ArticlePatch {
    fn validate(&self, errors: &mut ValidationErrors) {
        if self.title.is_null() {
            errors.add("title", "This field may not be null.");
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
struct CategoryOut {
    #[schema(read_only)]
    id: i32,
    name: String,
}

#[derive(Debug, Serialize, ToSchema)]
struct ArticleOut {
    #[schema(read_only)]
    id: i32,
    #[schema(read_only)]
    owner: String,
    title: String,
    category_id: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    category: Option<CategoryOut>,
}

struct ArticleResource;

impl ArticleResource {
    fn response(model: &article::Model) -> ArticleOut {
        ArticleOut {
            id: model.id,
            owner: model.owner.clone(),
            title: model.title.clone(),
            category_id: model.category_id,
            category: None,
        }
    }

    async fn allowed_category(ctx: &Ctx<'_>, id: i32) -> Result<Option<category::Model>, RestError> {
        let mut select = category::Entity::find().filter(category::Column::Id.eq(i64::from(id)));
        select = match ctx.caller.principal() {
            Some(principal) if principal.is_superuser => select,
            Some(principal) => select.filter(category::Column::Owner.eq(principal.username.clone())),
            None => select.filter(category::Column::Id.eq(-1_i64)),
        };
        select.one(ctx.db).await.map_err(RestError::internal)
    }

    async fn validate_category(ctx: &Ctx<'_>, id: Option<i32>) -> Result<(), RestError> {
        if let Some(id) = id
            && Self::allowed_category(ctx, id).await?.is_none()
        {
            return Err(RestError::field("category_id", "Select a valid related object."));
        }
        Ok(())
    }
}

#[caravel_rest::async_trait]
impl ModelResource for ArticleResource {
    type Model = article::Model;
    type Active = article::ActiveModel;
    type Pk = i32;
    type Create = ArticleCreate;
    type Update = ArticleUpdate;
    type Patch = ArticlePatch;
    type Response = ArticleOut;

    fn to_response(&self, model: &article::Model) -> ArticleOut {
        Self::response(model)
    }

    fn create(&self, dto: ArticleCreate) -> article::ActiveModel {
        article::ActiveModel {
            owner: Set(String::new()),
            title: Set(dto.title),
            category_id: Set(dto.category_id),
            ..Default::default()
        }
    }

    fn update(&self, active: &mut article::ActiveModel, dto: ArticleUpdate) {
        active.title = Set(dto.title);
        active.category_id = Set(dto.category_id);
    }

    fn patch(&self, active: &mut article::ActiveModel, dto: ArticlePatch) {
        if let Some(title) = dto.title.value() {
            active.title = Set(title.clone());
        }
        match dto.category_id {
            Patch::Value(id) => active.category_id = Set(Some(id)),
            Patch::Null => active.category_id = Set(None),
            Patch::Missing => {}
        }
    }

    fn permission(&self, _: caravel_rest::Operation) -> &dyn caravel_rest::Permission {
        &caravel_rest::permission::IsAuthenticated
    }

    fn scope(&self, caller: &Caller, select: Select<article::Entity>) -> Select<article::Entity> {
        match caller.principal() {
            Some(principal) if principal.is_superuser => select,
            Some(principal) => select.filter(article::Column::Owner.eq(principal.username.clone())),
            None => select.filter(article::Column::Id.eq(-1_i64)),
        }
    }

    fn include_spec(&self) -> IncludeSpec {
        IncludeSpec::allow(&["category"])
    }

    async fn serialize_many(
        &self,
        ctx: &Ctx<'_>,
        models: &[article::Model],
        include: &IncludeSet,
    ) -> Result<Vec<ArticleOut>, RestError> {
        let mut responses: Vec<_> = models.iter().map(Self::response).collect();
        if !include.contains("category") {
            return Ok(responses);
        }

        let ids: BTreeSet<_> = models.iter().filter_map(|model| model.category_id).collect();
        if ids.is_empty() {
            return Ok(responses);
        }
        let mut select = category::Entity::find().filter(category::Column::Id.is_in(ids));
        select = match ctx.caller.principal() {
            Some(principal) if principal.is_superuser => select,
            Some(principal) => select.filter(category::Column::Owner.eq(principal.username.clone())),
            None => select.filter(category::Column::Id.eq(-1_i64)),
        };
        let categories: BTreeMap<_, _> = select
            .all(ctx.db)
            .await
            .map_err(RestError::internal)?
            .into_iter()
            .map(|category| (category.id, category))
            .collect();
        for (model, response) in models.iter().zip(&mut responses) {
            response.category = model
                .category_id
                .and_then(|id| categories.get(&id))
                .map(|category| CategoryOut { id: category.id, name: category.name.clone() });
        }
        Ok(responses)
    }

    async fn before_create(&self, ctx: &Ctx<'_>, active: &mut article::ActiveModel) -> Result<(), RestError> {
        active.owner = Set(ctx.caller.require_authenticated()?.username.clone());
        let category_id = match &active.category_id {
            Set(id) | Unchanged(id) => *id,
            _ => None,
        };
        Self::validate_category(ctx, category_id).await
    }

    async fn before_update(
        &self,
        ctx: &Ctx<'_>,
        _current: &article::Model,
        active: &mut article::ActiveModel,
    ) -> Result<(), RestError> {
        if let Set(category_id) = &active.category_id {
            Self::validate_category(ctx, *category_id).await?;
        }
        Ok(())
    }
}

struct Fixture {
    app: App,
    openapi: Value,
    queries: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    async fn new() -> Self {
        let mut database = TestDatabase::new().await;
        let pk =
            if database.is_postgres() { "SERIAL PRIMARY KEY" } else { "INTEGER PRIMARY KEY AUTOINCREMENT" };
        database
            .db
            .execute_unprepared(&format!(
                "CREATE TABLE rest_related_categories (id {pk}, owner VARCHAR(50) NOT NULL, name VARCHAR(100) NOT NULL); \
                 CREATE TABLE rest_related_articles (id {pk}, owner VARCHAR(50) NOT NULL, title VARCHAR(100) NOT NULL, \
                 category_id INTEGER NULL REFERENCES rest_related_categories(id) ON DELETE RESTRICT)"
            ))
            .await
            .unwrap();
        let queries = Arc::new(Mutex::new(Vec::new()));
        let captured = queries.clone();
        database
            .db
            .set_metric_callback(move |info| captured.lock().unwrap().push(info.statement.sql.clone()));
        let audit = AuditLog::default();
        let api = RestRouter::new()
            .viewset(ViewSet::new(ArticleResource, database.db.clone()))
            .build(&RestConfig::default(), Arc::new(HeaderAuth), Arc::new(audit.clone()))
            .unwrap();
        let openapi = serde_json::to_value(&api.openapi).unwrap();
        let app = App::from_api(api, database, audit);
        queries.lock().unwrap().clear();
        Self { app, openapi, queries }
    }

    async fn category(&self, owner: &str, name: &str) -> i32 {
        category::ActiveModel {
            owner: Set(owner.to_owned()),
            name: Set(name.to_owned()),
            ..Default::default()
        }
        .insert(&self.app.db)
        .await
        .unwrap()
        .id
    }

    async fn article(&self, owner: &str, title: &str, category_id: Option<i32>) -> i32 {
        article::ActiveModel {
            owner: Set(owner.to_owned()),
            title: Set(title.to_owned()),
            category_id: Set(category_id),
            ..Default::default()
        }
        .insert(&self.app.db)
        .await
        .unwrap()
        .id
    }

    fn clear_queries(&self) {
        self.queries.lock().unwrap().clear();
    }

    fn select_count(&self) -> usize {
        self.queries
            .lock()
            .unwrap()
            .iter()
            .filter(|query| query.trim_start().to_ascii_uppercase().starts_with("SELECT"))
            .count()
    }
}

const ARTICLES: &str = "/api/v1/related-articles";

#[tokio::test]
async fn expansion_is_opt_in_scoped_and_batched() {
    let fixture = Fixture::new().await;
    let allowed = fixture.category("alice", "Engineering").await;
    let hidden = fixture.category("bob", "Private").await;
    fixture.article("alice", "Visible relation", Some(allowed)).await;
    fixture.article("alice", "Hidden relation", Some(hidden)).await;

    let plain = fixture.app.get(ARTICLES, Some("alice")).await;
    assert_eq!(plain.status, StatusCode::OK, "{:?}", plain.body);
    assert!(plain.body["results"].as_array().unwrap().iter().all(|row| row.get("category").is_none()));

    fixture.clear_queries();
    let expanded = fixture.app.get(&format!("{ARTICLES}?include=category"), Some("alice")).await;
    assert_eq!(expanded.status, StatusCode::OK, "{:?}", expanded.body);
    let rows = expanded.body["results"].as_array().unwrap();
    let visible = rows.iter().find(|row| row["title"] == "Visible relation").unwrap();
    let private = rows.iter().find(|row| row["title"] == "Hidden relation").unwrap();
    assert_eq!(visible["category"]["name"], "Engineering");
    assert!(private.get("category").is_none(), "related scope leaked: {private}");
    // The total came from the count cache (the plain list above warmed it):
    // page + one relation query, no COUNT.
    assert_eq!(
        fixture.select_count(),
        2,
        "page + one relation query (total from the count cache): {:?}",
        fixture.queries
    );

    for index in 0..8 {
        fixture.article("alice", &format!("Article {index}"), Some(allowed)).await;
    }
    // Direct SQL inserts bypass the framework's write invalidation, so the
    // cached total is stale for up to the TTL — and exact again past it.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    fixture.clear_queries();
    let many = fixture.app.get(&format!("{ARTICLES}?include=category"), Some("alice")).await;
    assert_eq!(many.status, StatusCode::OK);
    assert_eq!(many.body["count"], 10);
    assert_eq!(fixture.select_count(), 3, "list count + page + one relation query: {:?}", fixture.queries);
}

#[tokio::test]
async fn scalar_id_writes_are_explicit_and_related_targets_are_scoped() {
    let fixture = Fixture::new().await;
    let allowed = fixture.category("alice", "Engineering").await;
    let hidden = fixture.category("bob", "Private").await;

    let created = fixture
        .app
        .send(
            Method::POST,
            ARTICLES,
            Some("alice"),
            Some(json!({"title": "Allowed", "category_id": allowed})),
            &[],
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    assert_eq!(created.body["category_id"], allowed);
    assert!(created.body.get("category").is_none());

    for category_id in [hidden, 999_999] {
        let denied = fixture
            .app
            .send(
                Method::POST,
                ARTICLES,
                Some("alice"),
                Some(json!({"title": "Denied", "category_id": category_id})),
                &[],
            )
            .await;
        assert_eq!(denied.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", denied.body);
        assert_eq!(denied.body["errors"]["category_id"][0], "Select a valid related object.");
    }

    let nested = fixture
        .app
        .send(
            Method::POST,
            ARTICLES,
            Some("alice"),
            Some(json!({"title": "Nested", "category": {"id": allowed}})),
            &[],
        )
        .await;
    assert_eq!(nested.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", nested.body);
    assert_eq!(nested.body["errors"]["category"][0], "Unknown or read-only field.");
}

#[tokio::test]
async fn include_input_is_bounded_and_allowlisted() {
    let fixture = Fixture::new().await;
    for query in [
        "include=",
        "include=secret",
        "include=category,category",
        "include=category&include=category",
        "include=category%20",
    ] {
        let response = fixture.app.get(&format!("{ARTICLES}?{query}"), Some("alice")).await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST, "{query}: {:?}", response.body);
    }
    let oversized = "a".repeat(caravel_rest::related::MAX_INCLUDE_VALUE_CHARS + 1);
    let response = fixture.app.get(&format!("{ARTICLES}?include={oversized}"), Some("alice")).await;
    assert_eq!(response.status, StatusCode::BAD_REQUEST, "{:?}", response.body);
}

#[tokio::test]
async fn expanded_retrieve_etag_tracks_related_representation() {
    let fixture = Fixture::new().await;
    let category_id = fixture.category("alice", "Before").await;
    let article_id = fixture.article("alice", "Article", Some(category_id)).await;
    let uri = format!("{ARTICLES}/{article_id}?include=category");

    let first = fixture.app.get(&uri, Some("alice")).await;
    assert_eq!(first.status, StatusCode::OK);
    let old_etag = first.headers[header::ETAG].to_str().unwrap().to_owned();
    assert!(old_etag.starts_with("W/\""), "{old_etag}");

    let mut category = category::Entity::find_by_id(category_id)
        .one(&fixture.app.db)
        .await
        .unwrap()
        .unwrap()
        .into_active_model();
    category.name = Set("After".into());
    category.update(&fixture.app.db).await.unwrap();

    let changed =
        fixture.app.send(Method::GET, &uri, Some("alice"), None, &[("if-none-match", &old_etag)]).await;
    assert_eq!(changed.status, StatusCode::OK);
    assert_eq!(changed.body["category"]["name"], "After");
    let new_etag = changed.headers[header::ETAG].to_str().unwrap();
    assert_ne!(new_etag, old_etag);

    let cached =
        fixture.app.send(Method::GET, &uri, Some("alice"), None, &[("if-none-match", new_etag)]).await;
    assert_eq!(cached.status, StatusCode::NOT_MODIFIED);
}

#[tokio::test]
async fn openapi_documents_expansion_and_scalar_id_writes() {
    let fixture = Fixture::new().await;
    for operation in [
        &fixture.openapi["paths"][ARTICLES]["get"],
        &fixture.openapi["paths"][&format!("{ARTICLES}/{{id}}")]["get"],
    ] {
        let include = operation["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|parameter| parameter["name"] == "include")
            .expect("include parameter");
        assert!(include["description"].as_str().unwrap().contains("category"));
        assert_eq!(include["schema"]["maxLength"], caravel_rest::related::MAX_INCLUDE_VALUE_CHARS);
    }

    let schemas = fixture.openapi["components"]["schemas"].as_object().unwrap();
    assert!(schemas.contains_key("CategoryOut"));
    let category_schema = schemas["ArticleOut"]["properties"]["category"].to_string();
    assert!(category_schema.contains("#/components/schemas/CategoryOut"), "{category_schema}");
    let category_id_schema = &schemas["ArticleCreate"]["properties"]["category_id"];
    assert!(category_id_schema.to_string().contains("integer"), "{category_id_schema}");
    assert!(category_id_schema.to_string().contains("null"), "{category_id_schema}");
    assert!(schemas["ArticleCreate"]["properties"].get("category").is_none());
}
