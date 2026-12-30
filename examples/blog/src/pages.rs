//! The public front end: an index, a page per post and a comment form (`caravel-web`, ADR-0024).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{ConnectInfo, FromRef, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use caravel_http::{ApiError, RateLimit};
use caravel_orm::{AdminModel, JsonMap, ValidationErrors, is_foreign_key_violation, validate_record};
use caravel_web::rust_embed::RustEmbed;
use caravel_web::{
    Form, FormData, FormField, FormView, FromForm, Page, PageError, StaticFiles, Templates, Visitor, Web,
    see_other,
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, DbErr, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect,
};

use crate::{comment, post};

/// Comments accepted per client address per [`COMMENT_WINDOW`], valid or not.
pub const COMMENTS_PER_WINDOW: usize = 10;
pub const COMMENT_WINDOW: Duration = Duration::from_secs(60);
const MAX_COMMENT_CHARS: usize = 2000;
/// A post page shows its newest comments only.
const COMMENTS_SHOWN: u64 = 100;

#[derive(RustEmbed)]
#[crate_path = "caravel_web::rust_embed"]
#[folder = "templates/"]
struct Html;

#[derive(RustEmbed)]
#[crate_path = "caravel_web::rust_embed"]
#[folder = "static/"]
struct Assets;

/// The embedded stylesheet and icon, served by `StaticFiles::router`. `reload` as for [`templates`].
pub fn static_files(reload: bool) -> StaticFiles {
    let files = StaticFiles::embedded::<Assets>().unwrap_or_else(|e| panic!("invalid static file: {e}"));
    if !reload {
        return files;
    }
    files
        .reload_from(concat!(env!("CARGO_MANIFEST_DIR"), "/static"))
        .unwrap_or_else(|e| panic!("cannot reload static files: {e}"))
}

/// The embedded templates. With `reload` (the `reload_templates` setting, debug builds only) they are read from the
/// source tree for every page instead.
pub fn templates(reload: bool) -> Templates {
    let templates = Templates::embedded::<Html>().unwrap_or_else(|e| panic!("invalid template: {e}"));
    if !reload {
        return templates;
    }
    templates
        .reload_from(concat!(env!("CARGO_MANIFEST_DIR"), "/templates"))
        .unwrap_or_else(|e| panic!("cannot reload templates: {e}"))
}

#[derive(Clone)]
struct Pages {
    db: DatabaseConnection,
    web: Web,
    limiter: Arc<dyn RateLimit>,
}

impl FromRef<Pages> for Web {
    fn from_ref(pages: &Pages) -> Web {
        pages.web.clone()
    }
}

/// The page routes. The caller wraps them in `caravel_http::apply_base_layers`.
pub fn router(db: DatabaseConnection, web: Web, limiter: Arc<dyn RateLimit>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/posts/{id}", get(show_post))
        .route("/posts/{id}/comments", axum::routing::post(add_comment))
        .with_state(Pages { db, web, limiter })
}

/// The 25 newest published posts, for the index and for `GET /api/posts`.
pub async fn newest_published(db: &DatabaseConnection) -> Result<Vec<post::Model>, DbErr> {
    post::Entity::find()
        .filter(post::Column::Published.eq(true))
        .order_by_desc(post::Column::Id)
        .limit(25)
        .all(db)
        .await
}

async fn index(State(app): State<Pages>, visitor: Visitor) -> Result<Page, PageError> {
    let posts = newest_published(&app.db).await.map_err(internal)?;
    Ok(visitor.page("index.html").with("posts", posts))
}

async fn show_post(
    State(app): State<Pages>,
    Path(id): Path<String>,
    visitor: Visitor,
) -> Result<Page, PageError> {
    let Some(post) = published_post(&app.db, &id).await? else {
        return Ok(visitor.page("not_found.html").status(StatusCode::NOT_FOUND));
    };
    post_page(&app.db, &visitor, &post, FormView::blank::<CommentForm>()).await
}

async fn add_comment(
    State(app): State<Pages>,
    Path(id): Path<String>,
    peer: Result<ConnectInfo<SocketAddr>, axum::extract::rejection::ExtensionRejection>,
    form: Form<CommentForm>,
) -> Result<Response, PageError> {
    let peer = peer.map_or_else(|_| "unknown".to_owned(), |ConnectInfo(addr)| addr.ip().to_string());
    app.limiter
        .check(&peer)
        .await
        .map_err(|retry| ApiError::TooManyRequests { retry_after_secs: retry.as_secs().max(1) })?;

    let Form { visitor, value, view } = form;
    let Some(post) = published_post(&app.db, &id).await? else {
        return Ok(visitor.page("not_found.html").status(StatusCode::NOT_FOUND).into_response());
    };
    let comment = match value.and_then(|comment| comment.attribute_to(&visitor)) {
        Ok((author, body)) => comment::ActiveModel {
            post_id: Set(post.id),
            author: Set(author),
            signed_in: Set(visitor.principal().is_some()),
            body: Set(body),
            ..Default::default()
        },
        Err(errors) => {
            let page = post_page(&app.db, &visitor, &post, view.with_errors(&errors)).await?;
            return Ok(page.status(StatusCode::UNPROCESSABLE_ENTITY).into_response());
        }
    };
    match comment.insert(&app.db).await {
        Ok(_) => see_other(&format!("/posts/{}#comments", post.id)),
        // The post was deleted in the meantime.
        Err(e) if is_foreign_key_violation(&e) => Err(ApiError::NotFound.into()),
        Err(e) => Err(internal(e)),
    }
}

/// `None` alike for a post that does not exist, is not published, or has an id that is no number.
async fn published_post(db: &DatabaseConnection, id: &str) -> Result<Option<post::Model>, PageError> {
    // `i64`, like every other lookup by id: PostgreSQL caches statements by text, so widths must not differ.
    let Ok(id) = id.parse::<i64>() else { return Ok(None) };
    post::Entity::find()
        .filter(post::Column::Id.eq(id))
        .filter(post::Column::Published.eq(true))
        .one(db)
        .await
        .map_err(internal)
}

async fn post_page(
    db: &DatabaseConnection,
    visitor: &Visitor,
    post: &post::Model,
    form: FormView,
) -> Result<Page, PageError> {
    let comments = comment::Entity::find()
        .filter(comment::Column::PostId.eq(i64::from(post.id)))
        .order_by_desc(comment::Column::Id)
        .limit(COMMENTS_SHOWN)
        .all(db)
        .await
        .map_err(internal)?;
    Ok(visitor.page("post.html").with("post", post).with("comments", comments).with("form", form))
}

struct CommentForm {
    author: Option<String>,
    body: String,
}

impl FromForm for CommentForm {
    const FIELDS: &'static [FormField] = &[FormField::new("author"), FormField::new("body")];

    fn from_form(data: &FormData) -> Result<Self, ValidationErrors> {
        let mut errors = ValidationErrors::new();
        let author = data.get("author").map(|a| a.trim().to_owned());
        // Browsers send CRLF.
        let body = data.get("body").map(|b| b.replace("\r\n", "\n"));
        if body.is_none() {
            errors.add("body", "This field is required.");
        }
        if body.as_ref().is_some_and(|b| b.chars().count() > MAX_COMMENT_CHARS) {
            errors.add("body", format!("Ensure this field has no more than {MAX_COMMENT_CHARS} characters."));
        }
        // Blank and over-long values by the model's own rules, as in the admin.
        let submitted: JsonMap = [("author", &author), ("body", &body)]
            .into_iter()
            .filter_map(|(name, value)| Some((name.to_owned(), value.clone()?.into())))
            .collect();
        if let Err(more) = validate_record(&comment::Model::META, &submitted) {
            errors.extend(more);
        }
        errors.into_result().map(|()| Self { author, body: body.unwrap_or_default() })
    }
}

impl CommentForm {
    /// `(author, body)`: signed-in visitors comment under their username and nothing else, others under the name they
    /// give.
    fn attribute_to(self, visitor: &Visitor) -> Result<(String, String), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        match (visitor.principal(), self.author) {
            (Some(p), None) => return Ok((p.username.clone(), self.body)),
            (None, Some(author)) => return Ok((author, self.body)),
            (Some(_), Some(_)) => {
                errors.add(ValidationErrors::NON_FIELD, "You are signed in and comment under your username.")
            }
            (None, None) => errors.add("author", "This field is required."),
        }
        Err(errors)
    }
}

fn internal(e: DbErr) -> PageError {
    eprintln!("page query failed: {e}");
    ApiError::Internal.into()
}
