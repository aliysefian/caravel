//! A tiny REST application over a real database (SQLite, or PostgreSQL when `CARAVEL_TEST_DATABASE_URL`
//! is set) used by the framework's own tests. Authentication is a header-driven `Authenticator` so these
//! tests exercise the framework without the admin; `examples/blog/tests/rest*.rs` cover the real
//! admin-session integration.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use caravel_http::{ApiError, AuditEvent, AuditSink, Authenticator, Principal};
use caravel_orm::AdminModel;
use caravel_orm::sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, Select,
};
use caravel_orm::testing::TestDatabase;
use caravel_rest::validate::check;
use caravel_rest::{
    Caller, ModelResource, Patch, RestApi, RestConfig, RestRouter, Validate, ValidationErrors, ViewSet,
};
use http_body_util::BodyExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tower::ServiceExt;
use utoipa::ToSchema;

pub mod note {
    use caravel_orm::AdminModel;
    use caravel_orm::sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, AdminModel, serde::Serialize)]
    #[sea_orm(table_name = "rest_notes")]
    #[admin(name = "Note", slug = "notes")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[admin(max_length = 50, filterable)]
        pub owner: String,
        #[admin(max_length = 100, searchable)]
        pub title: String,
        #[admin(text, blank)]
        pub body: String,
        #[admin(filterable)]
        pub locked: bool,
        #[admin(filterable, min = 0, max = 10)]
        pub rank: i32,
        #[admin(filterable)]
        pub score: Option<i64>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NoteCreate {
    #[schema(max_length = 100)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub rank: i32,
    pub score: Option<i64>,
}

fn title_rules(e: &mut ValidationErrors, t: &str) {
    check::not_blank(e, "title", t);
    check::max_chars(e, "title", t, 100);
}

impl Validate for NoteCreate {
    fn validate(&self, e: &mut ValidationErrors) {
        title_rules(e, &self.title);
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NoteUpdate {
    pub title: String,
    pub body: String,
    pub rank: i32,
    pub score: Option<i64>,
}

impl Validate for NoteUpdate {
    fn validate(&self, e: &mut ValidationErrors) {
        title_rules(e, &self.title);
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NotePatch {
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub title: Patch<String>,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub body: Patch<String>,
    #[serde(default)]
    #[schema(value_type = Option<i32>)]
    pub rank: Patch<i32>,
    #[serde(default)]
    #[schema(value_type = Option<i64>)]
    pub score: Patch<i64>,
}

impl Validate for NotePatch {
    fn validate(&self, e: &mut ValidationErrors) {
        for (name, null) in
            [("title", self.title.is_null()), ("body", self.body.is_null()), ("rank", self.rank.is_null())]
        {
            if null {
                e.add(name, "This field may not be null.");
            }
        }
        if let Some(t) = self.title.value() {
            title_rules(e, t);
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct NoteOut {
    #[schema(read_only)]
    pub id: i32,
    #[schema(read_only)]
    pub owner: String,
    pub title: String,
    pub body: String,
    #[schema(read_only)]
    pub locked: bool,
    pub rank: i32,
    pub score: Option<i64>,
}

/// Owner-scoped notes: callers see only their own; locked notes cannot be changed or deleted.
pub struct NoteResource;

#[caravel_rest::async_trait]
impl ModelResource for NoteResource {
    type Model = note::Model;
    type Active = note::ActiveModel;
    type Pk = i32;
    type Create = NoteCreate;
    type Update = NoteUpdate;
    type Patch = NotePatch;
    type Response = NoteOut;

    fn to_response(&self, m: &note::Model) -> NoteOut {
        NoteOut {
            id: m.id,
            owner: m.owner.clone(),
            title: m.title.clone(),
            body: m.body.clone(),
            locked: m.locked,
            rank: m.rank,
            score: m.score,
        }
    }

    fn create(&self, d: NoteCreate) -> note::ActiveModel {
        note::ActiveModel {
            title: Set(d.title),
            body: Set(d.body),
            rank: Set(d.rank),
            score: Set(d.score),
            locked: Set(false),
            owner: Set(String::new()), // filled from the caller in `before_create`
            ..Default::default()
        }
    }

    fn update(&self, a: &mut note::ActiveModel, d: NoteUpdate) {
        a.title = Set(d.title);
        a.body = Set(d.body);
        a.rank = Set(d.rank);
        a.score = Set(d.score);
    }

    fn patch(&self, a: &mut note::ActiveModel, d: NotePatch) {
        if let Some(v) = d.title.value() {
            a.title = Set(v.clone());
        }
        if let Some(v) = d.body.value() {
            a.body = Set(v.clone());
        }
        if let Some(v) = d.rank.value() {
            a.rank = Set(*v);
        }
        match d.score {
            Patch::Value(v) => a.score = Set(Some(v)),
            Patch::Null => a.score = Set(None),
            Patch::Missing => {}
        }
    }

    fn permission(&self, _: caravel_rest::Operation) -> &dyn caravel_rest::Permission {
        &caravel_rest::permission::IsAuthenticated
    }

    fn scope(&self, caller: &Caller, select: Select<note::Entity>) -> Select<note::Entity> {
        match caller.principal() {
            Some(p) if p.is_superuser => select,
            Some(p) => select.filter(note::Column::Owner.eq(p.username.clone())),
            None => select.filter(note::Column::Id.eq(-1)),
        }
    }

    fn object_permission(&self, _: &Caller, op: caravel_rest::Operation, m: &note::Model) -> bool {
        op.is_safe() || !m.locked
    }

    fn query_spec(&self) -> caravel_rest::query::QuerySpec {
        use caravel_rest::query::FilterOp::*;
        caravel_rest::query::QuerySpec::from_meta(&<note::Model as AdminModel>::META)
            .allow(&<note::Model as AdminModel>::META, "rank", &[Gt, Gte, Lt, Lte])
            .allow(&<note::Model as AdminModel>::META, "title", &[Contains, StartsWith])
            .order_by(&["id", "rank", "title"])
    }

    async fn before_create(
        &self,
        ctx: &caravel_rest::Ctx<'_>,
        a: &mut note::ActiveModel,
    ) -> Result<(), caravel_rest::RestError> {
        a.owner = Set(ctx.caller.require_authenticated()?.username.clone());
        Ok(())
    }
}

/// Same resource contract with alternate pagination, used to verify pagination is pluggable end to end.
pub struct AlternateNoteResource {
    cursor: bool,
}

impl AlternateNoteResource {
    pub fn limit_offset() -> Self {
        Self { cursor: false }
    }

    pub fn cursor() -> Self {
        Self { cursor: true }
    }
}

#[caravel_rest::async_trait]
impl ModelResource for AlternateNoteResource {
    type Model = note::Model;
    type Active = note::ActiveModel;
    type Pk = i32;
    type Create = NoteCreate;
    type Update = NoteUpdate;
    type Patch = NotePatch;
    type Response = NoteOut;

    fn to_response(&self, model: &note::Model) -> NoteOut {
        NoteResource.to_response(model)
    }

    fn create(&self, dto: NoteCreate) -> note::ActiveModel {
        NoteResource.create(dto)
    }

    fn update(&self, active: &mut note::ActiveModel, dto: NoteUpdate) {
        NoteResource.update(active, dto);
    }

    fn patch(&self, active: &mut note::ActiveModel, dto: NotePatch) {
        NoteResource.patch(active, dto);
    }

    fn permission(&self, op: caravel_rest::Operation) -> &dyn caravel_rest::Permission {
        NoteResource.permission(op)
    }

    fn scope(&self, caller: &Caller, select: Select<note::Entity>) -> Select<note::Entity> {
        NoteResource.scope(caller, select)
    }

    fn object_permission(&self, caller: &Caller, op: caravel_rest::Operation, model: &note::Model) -> bool {
        NoteResource.object_permission(caller, op, model)
    }

    fn query_spec(&self) -> caravel_rest::query::QuerySpec {
        NoteResource.query_spec()
    }

    fn pagination(&self) -> Box<dyn caravel_rest::query::Pagination> {
        if self.cursor {
            Box::new(caravel_rest::query::CursorPagination::new(3, 10))
        } else {
            Box::new(caravel_rest::query::LimitOffsetPagination::new(3, 10))
        }
    }

    async fn before_create(
        &self,
        ctx: &caravel_rest::Ctx<'_>,
        active: &mut note::ActiveModel,
    ) -> Result<(), caravel_rest::RestError> {
        NoteResource.before_create(ctx, active).await
    }
}

/// `x-user: alice|bob|root|ghost`. Absent → anonymous; unknown name → 401.
pub struct HeaderAuth;

pub fn user(name: &str) -> Option<Principal> {
    match name {
        "alice" => Some(Principal::new(1, "alice", false, [])),
        "bob" => Some(Principal::new(2, "bob", false, [])),
        "root" => Some(Principal::new(3, "root", true, [])),
        _ => None,
    }
}

#[async_trait]
impl Authenticator for HeaderAuth {
    async fn authenticate(&self, parts: &Parts) -> Result<Option<Principal>, ApiError> {
        match parts.headers.get("x-user").and_then(|v| v.to_str().ok()) {
            None => Ok(None),
            Some(name) => user(name).map(Some).ok_or(ApiError::Unauthorized),
        }
    }
}

#[derive(Default, Clone)]
pub struct AuditLog(pub Arc<Mutex<Vec<AuditEvent>>>);

#[async_trait]
impl AuditSink for AuditLog {
    async fn record(&self, e: AuditEvent) {
        self.0.lock().unwrap().push(e);
    }
    async fn record_in_transaction(
        &self,
        _: &sea_orm::DatabaseTransaction,
        e: AuditEvent,
    ) -> Result<(), String> {
        self.record(e).await;
        Ok(())
    }
}

pub struct Resp {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Value,
}

pub struct App {
    pub router: Router,
    pub db: DatabaseConnection,
    pub audit: AuditLog,
    pub t: TestDatabase,
}

pub async fn database() -> TestDatabase {
    let t = TestDatabase::new().await;
    let pk = if t.is_postgres() { "SERIAL PRIMARY KEY" } else { "INTEGER PRIMARY KEY AUTOINCREMENT" };
    t.db.execute_unprepared(&format!(
        "CREATE TABLE rest_notes (id {pk}, owner VARCHAR(50) NOT NULL, title VARCHAR(100) NOT NULL, \
         body TEXT NOT NULL, locked BOOLEAN NOT NULL, rank INTEGER NOT NULL, score BIGINT NULL)"
    ))
    .await
    .unwrap();
    t
}

impl App {
    pub async fn new() -> Self {
        Self::with(
            RestConfig {
                docs: caravel_rest::DocsConfig {
                    access: caravel_rest::DocsAccess::Public,
                    ..Default::default()
                },
                ..Default::default()
            },
            |r, db| r.viewset(ViewSet::new(NoteResource, db)),
        )
        .await
    }

    /// Build with a custom config / registration.
    pub async fn with(
        config: RestConfig,
        register: impl FnOnce(RestRouter, DatabaseConnection) -> RestRouter,
    ) -> Self {
        let t = database().await;
        let audit = AuditLog::default();
        let api = register(RestRouter::new(), t.db.clone())
            .build(&config, Arc::new(HeaderAuth), Arc::new(audit.clone()))
            .unwrap_or_else(|e| panic!("{e:?}"));
        Self::from_api(api, t, audit)
    }

    pub fn from_api(api: RestApi, t: TestDatabase, audit: AuditLog) -> Self {
        Self { router: api.router, db: t.db.clone(), audit, t }
    }

    pub async fn send(
        &self,
        method: Method,
        uri: &str,
        user: Option<&str>,
        body: Option<Value>,
        extra: &[(&str, &str)],
    ) -> Resp {
        let mut b = Request::builder().method(method).uri(uri);
        if body.is_some() {
            b = b.header(header::CONTENT_TYPE, "application/json");
        }
        if let Some(u) = user {
            b = b.header("x-user", u);
        }
        for (k, v) in extra {
            b = b.header(*k, *v);
        }
        let req = b.body(Body::from(body.map(|v| v.to_string()).unwrap_or_default())).unwrap();
        self.run(req).await
    }

    pub async fn raw(
        &self,
        method: Method,
        uri: &str,
        user: Option<&str>,
        content_type: &str,
        body: &str,
    ) -> Resp {
        let mut b = Request::builder().method(method).uri(uri).header(header::CONTENT_TYPE, content_type);
        if let Some(u) = user {
            b = b.header("x-user", u);
        }
        self.run(b.body(Body::from(body.to_owned())).unwrap()).await
    }

    async fn run(&self, req: Request<Body>) -> Resp {
        let res = self.router.clone().oneshot(req).await.unwrap();
        let (parts, body) = res.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        let body =
            serde_json::from_slice(&bytes).unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into()));
        Resp { status: parts.status, headers: parts.headers, body }
    }

    pub async fn get(&self, uri: &str, user: Option<&str>) -> Resp {
        self.send(Method::GET, uri, user, None, &[]).await
    }

    /// Insert directly into the table (bypassing REST), returning the id.
    pub async fn seed(&self, owner: &str, title: &str, locked: bool, rank: i32) -> i32 {
        note::ActiveModel {
            owner: Set(owner.into()),
            title: Set(title.into()),
            body: Set(String::new()),
            locked: Set(locked),
            rank: Set(rank),
            score: Set(None),
            ..Default::default()
        }
        .insert_one(&self.db)
        .await
    }

    pub async fn count(&self) -> u64 {
        use caravel_orm::sea_orm::PaginatorTrait;
        note::Entity::find().count(&self.db).await.unwrap()
    }

    pub async fn etag(&self, uri: &str, user: &str) -> String {
        let r = self.get(uri, Some(user)).await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
        r.headers[header::ETAG].to_str().unwrap().to_owned()
    }
}

#[allow(async_fn_in_trait)]
pub trait InsertOne {
    async fn insert_one(self, db: &DatabaseConnection) -> i32;
}

impl InsertOne for note::ActiveModel {
    async fn insert_one(self, db: &DatabaseConnection) -> i32 {
        use caravel_orm::sea_orm::ActiveModelTrait;
        self.insert(db).await.unwrap().id
    }
}
