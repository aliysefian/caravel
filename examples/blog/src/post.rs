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
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
