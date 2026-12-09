use caravel_orm::AdminModel;
use sea_orm::entity::prelude::*;

/// One declaration drives the SeaORM entity and the admin/REST metadata (limits, searchable, filterable ...).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "{{slug}}")]
#[admin(name = "{{Model}}", slug = "{{slug}}")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    #[admin(max_length = 200, searchable)]
    pub title: String,
    #[admin(text, blank)]
    pub body: String,
    #[admin(filterable)]
    pub done: bool,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
