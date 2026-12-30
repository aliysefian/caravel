use caravel_orm::AdminModel;
use sea_orm::entity::prelude::*;

/// One declaration drives: the SeaORM entity (via `DeriveEntityModel`) and the
/// admin metadata, validation and CRUD adapter (via `AdminModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, AdminModel, serde::Serialize)]
#[sea_orm(table_name = "blog_posts")]
#[admin(name = "Post", slug = "posts", full_text = "blog_posts_fts")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    #[admin(max_length = 200, searchable)]
    pub title: String,
    #[admin(text, blank)]
    pub content: String,
    #[admin(filterable)]
    pub published: bool,
    /// Shown on the post's page, so it is also readable at `/media/...` (see `crate::router`).
    #[admin(image)]
    pub cover: Option<String>,
    /// Not public, unlike the rest: `/api/posts` and the templates never see it.
    #[admin(file, accept = "pdf, txt, zip", max_bytes = 10_485_760)]
    #[serde(skip_serializing)]
    pub attachment: Option<String>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
