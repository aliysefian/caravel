use caravel_orm::{AdminModel, sea_orm::entity::prelude::*};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "prices")]
#[admin(name = "Price", slug = "prices")]
struct Model {
    #[sea_orm(primary_key)]
    id: i32,
    amount: Decimal,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

fn main() {}
