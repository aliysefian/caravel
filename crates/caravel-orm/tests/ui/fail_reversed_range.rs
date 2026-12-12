use caravel_orm::{AdminModel, sea_orm::entity::prelude::*};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "bad_range")]
#[admin(name = "Bad", slug = "bad")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    #[admin(min = 10, max = 1)]
    pub rank: i32,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}

fn main() {}
