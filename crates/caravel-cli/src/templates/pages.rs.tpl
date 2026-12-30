//! The public pages. The HTML is in `templates/`, what it links to in `static/`; both are embedded in the binary.

use std::sync::Arc;

use axum::Router;
use axum::extract::{FromRef, State};
use axum::routing::get;
use caravel_http::{ApiError, apply_base_layers};
use caravel_web::rust_embed::RustEmbed;
use caravel_web::{Page, PageError, StaticFiles, Templates, Visitor, Web};
use sea_orm::{DatabaseConnection, EntityTrait, PaginatorTrait};

use crate::note;

#[derive(RustEmbed)]
#[crate_path = "caravel_web::rust_embed"]
#[folder = "templates/"]
struct Html;

#[derive(RustEmbed)]
#[crate_path = "caravel_web::rust_embed"]
#[folder = "static/"]
struct Assets;

pub fn static_files() -> StaticFiles {
    StaticFiles::embedded::<Assets>().unwrap_or_else(|e| panic!("invalid static file: {e}"))
}

pub fn templates(files: &StaticFiles) -> Templates {
    Templates::embedded::<Html>()
        .unwrap_or_else(|e| panic!("invalid template: {e}"))
        .with_static(files)
}

#[derive(Clone)]
struct Pages {
    db: DatabaseConnection,
    web: Web,
    title: Arc<str>,
}

impl FromRef<Pages> for Web {
    fn from_ref(pages: &Pages) -> Web {
        pages.web.clone()
    }
}

pub fn router(db: DatabaseConnection, web: Web, title: &str, files: &StaticFiles) -> Router {
    let pages = Router::new()
        .route("/", get(index))
        .with_state(Pages { db, web, title: title.into() });
    // Security headers, body limit and timeout. The admin and the REST API bring their own.
    apply_base_layers(pages.merge(files.router()))
}

async fn index(State(app): State<Pages>, visitor: Visitor) -> Result<Page, PageError> {
    let notes = note::Entity::find().count(&app.db).await.map_err(|e| {
        eprintln!("page query failed: {e}");
        ApiError::Internal
    })?;
    // Only the number: this page is public, and nobody said the notes are.
    Ok(visitor.page("index.html").with("title", &*app.title).with("notes", notes))
}
