use caravel_orm::{AdminModel, sea_orm::entity::prelude::*};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "things")]
#[admin(name = "Thing", slug = "things", full_text = "things_fts; DROP TABLE things")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    #[admin(max_length = 20, searchable)]
    pub name: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}

fn main() {}
