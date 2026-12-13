use axum::Json;
use axum::extract::State;
use axum::http::{Method, StatusCode};
use caravel_orm::{AdminModel, RowPolicy};
use caravel_rest::Grant;
use caravel_rest::RestError;
use caravel_rest::permission::{Operation, Permission};
use caravel_rest::query::QuerySpec;
use caravel_rest::{ActionRoute, ActionSpec, Caller, ModelResource, NoInput, Reply};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter, Select,
};

use super::permissions::PublicReadGrantedWrite;
use super::serializers::{
    NoteCreate, NotePatch, NoteResponse, NoteUpdate, PostCreate, PostPatch, PostResponse, PostUpdate,
};
use super::services;
use crate::note;
use crate::post;

pub struct PostResource;

impl ModelResource for PostResource {
    type Model = post::Model;
    type Active = post::ActiveModel;
    type Pk = i32;
    type Create = PostCreate;
    type Update = PostUpdate;
    type Patch = PostPatch;
    type Response = PostResponse;

    fn to_response(&self, m: &post::Model) -> PostResponse {
        PostResponse::from(m)
    }

    fn create(&self, dto: PostCreate) -> post::ActiveModel {
        // Explicit mapping: new posts always start unpublished, whatever the client sends.
        post::ActiveModel {
            title: Set(dto.title),
            content: Set(dto.content),
            published: Set(false),
            ..Default::default()
        }
    }

    fn update(&self, a: &mut post::ActiveModel, dto: PostUpdate) {
        a.title = Set(dto.title);
        a.content = Set(dto.content);
    }

    fn patch(&self, a: &mut post::ActiveModel, dto: PostPatch) {
        if let Some(t) = dto.title.value() {
            a.title = Set(t.clone());
        }
        if let Some(c) = dto.content.value() {
            a.content = Set(c.clone());
        }
    }

    fn permission(&self, _op: Operation) -> &dyn Permission {
        &PublicReadGrantedWrite
    }

    /// Query scoping: without the admin's `view` grant on posts, only published posts exist.
    fn scope(&self, caller: &Caller, select: Select<post::Entity>) -> Select<post::Entity> {
        match caller.principal() {
            Some(p) if p.can(<post::Model as AdminModel>::META.slug, "view") => select,
            _ => select.filter(post::Column::Published.eq(true)),
        }
    }

    fn query_spec(&self) -> QuerySpec {
        // Defaults from the model's flags: filter by `published` (exact), search `title`, order by sortable fields.
        QuerySpec::from_meta(&<post::Model as AdminModel>::META)
    }
}

/// Notes through REST: the row-level permissions demo (ADR-0020).
///
/// Model-level access is the default (`ModelPermissions`: closed until granted),
/// and `scope` applies the same owner-only rule the admin adapter enforces via
/// [`note::NoteOwnerPolicy`]: a caller sees — and may write — only their own
/// notes; superusers see everything. Out-of-scope rows are 404, never 403.
pub struct NoteResource;

impl ModelResource for NoteResource {
    type Model = note::Model;
    type Active = note::ActiveModel;
    type Pk = i32;
    type Create = NoteCreate;
    type Update = NoteUpdate;
    type Patch = NotePatch;
    type Response = NoteResponse;

    fn to_response(&self, m: &note::Model) -> NoteResponse {
        NoteResponse::from(m)
    }

    fn create(&self, dto: NoteCreate) -> note::ActiveModel {
        // `owner_id` is validated (>= 1) by the DTO; the shared row policy's
        // create hook (`row_policy` below) then refuses any owner but the caller
        // for non-superusers, exactly as on the admin surface.
        note::ActiveModel { owner_id: Set(dto.owner_id), body: Set(dto.body), ..Default::default() }
    }

    fn update(&self, a: &mut note::ActiveModel, dto: NoteUpdate) {
        a.body = Set(dto.body);
    }

    fn patch(&self, a: &mut note::ActiveModel, dto: NotePatch) {
        if let Some(b) = dto.body.value() {
            a.body = Set(b.clone());
        }
    }

    /// The same policy the admin adapter uses: its create hook runs here too.
    fn row_policy(&self) -> Option<&dyn RowPolicy> {
        Some(&note::NoteOwnerPolicy)
    }

    /// Row-level scoping: the owner-only condition, shared with the admin's
    /// adapter policy. Anonymous callers match no row (fail closed).
    fn scope(&self, caller: &Caller, select: Select<note::Entity>) -> Select<note::Entity> {
        match caller.principal() {
            Some(p) if p.is_superuser => select,
            Some(p) => select.filter(note::owner_condition(p.id)),
            None => select.filter(note::owner_condition(-1)),
        }
    }

    fn query_spec(&self) -> QuerySpec {
        QuerySpec::from_meta(&<note::Model as AdminModel>::META)
    }
}

/// `POST /posts/{id}/publish`
pub fn publish_action() -> ActionRoute<PostResource> {
    ActionRoute::new(
        ActionSpec::detail("publish", Method::POST, Grant::Change)
            .summary("Publish a post")
            .description(
                "Marks the post as published. Fails with 409 if it already is, and 422 if it has no content.",
            )
            .status(StatusCode::OK),
        |call: caravel_rest::ActionCall<PostResource, NoInput>| async move {
            let post = call.object.as_ref().expect("detail action");
            services::check_publishable(post)?;
            let saved = call.save(|_, a| a.published = Set(true)).await?;
            Ok(Reply::new(PostResponse::from(&saved)).with_etag(&saved.to_record()))
        },
    )
}

/// A function-based view: a plain async Axum handler. Authentication, permissions and the response are written
/// by hand; the `#[utoipa::path]` attribute is its documentation and `routes!` registers both together.
#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct BlogSummary {
    pub total: u64,
    pub published: u64,
}

#[utoipa::path(
    get,
    path = "/summary",
    operation_id = "blog_summary",
    tag = "blog",
    summary = "Post counts",
    responses(
        (status = 200, description = "Counts of all and of published posts.", body = BlogSummary),
        (status = 401, description = "Authentication required.", body = caravel_rest::Problem, content_type = "application/problem+json"),
    ),
    security(("sessionCookie" = []))
)]
pub async fn summary(
    State(db): State<DatabaseConnection>,
    caller: Caller,
) -> Result<Json<BlogSummary>, RestError> {
    caller.require_authenticated()?;
    let total = post::Entity::find().count(&db).await.map_err(RestError::internal)?;
    let published = post::Entity::find()
        .filter(post::Column::Published.eq(true))
        .count(&db)
        .await
        .map_err(RestError::internal)?;
    Ok(Json(BlogSummary { total, published }))
}
