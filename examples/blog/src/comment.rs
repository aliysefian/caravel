//! The `Comment` model: written by visitors through the public post page (see `pages.rs`), moderated by staff in the
//! admin. It is plain text and not part of the REST API.

use caravel_orm::AdminModel;
use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, AdminModel, serde::Serialize)]
#[sea_orm(table_name = "blog_comments")]
#[admin(name = "Comment", slug = "comments")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    #[admin(filterable, fk = "posts", fk_table = "blog_posts")]
    pub post_id: i32,
    /// As long as a username may be: a signed-in author's name is copied here.
    #[admin(max_length = 150, searchable)]
    pub author: String,
    /// The author was signed in, so `author` is an account name and not merely claimed.
    #[admin(filterable)]
    pub signed_in: bool,
    #[admin(text)]
    pub body: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
