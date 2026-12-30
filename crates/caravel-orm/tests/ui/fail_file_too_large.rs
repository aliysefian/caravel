use caravel_orm::{AdminModel, sea_orm::entity::prelude::*};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "things")]
#[admin(name = "Thing", slug = "things")]
pub struct Model {
    #[sea_orm(primary_key)] pub id: i32,
    #[admin(file, accept = "zip", max_bytes = 40_000_000)] pub document: Option<String>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}

fn main() {}
