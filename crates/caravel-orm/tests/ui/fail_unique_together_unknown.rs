use caravel_orm::AdminModel;
use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "bad_unique")]
#[admin(name = "Bad", slug = "bad", unique_together = "left_id,right_id")]
pub struct Model {
    #[sea_orm(primary_key)] pub id: i32,
    pub left_id: i32,
}
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}

fn main() {}
