use caravel_orm::{AdminModel, sea_orm::entity::prelude::*};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "bad_pattern")]
#[admin(name = "Bad", slug = "bad")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    #[admin(pattern = "^yes$")]
    pub enabled: bool,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}

fn main() {}
