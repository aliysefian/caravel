use caravel_orm::{AdminModel, sea_orm::entity::prelude::*};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "things")]
#[admin(name = "Thing", slug = "things")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    #[admin(max_length = 10)]
    pub name: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}

fn main() {
    assert_eq!(<Model as AdminModel>::META.verbose_name_plural, "Things");
}
