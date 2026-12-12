use caravel_orm::{AdminModel, sea_orm::entity::prelude::*};

#[derive(Clone, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum, serde::Serialize, serde::Deserialize)]
#[sea_orm(rs_type = "String", db_type = "String(StringLen::N(12))")]
#[serde(rename_all = "snake_case")]
enum State {
    #[sea_orm(string_value = "open")]
    Open,
    #[sea_orm(string_value = "closed")]
    Closed,
}

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "extended")]
#[admin(name = "Extended", slug = "extended")]
struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    id: Uuid,
    date: Date,
    time: ChronoTime,
    at: DateTimeUtc,
    #[sea_orm(column_type = "Decimal(Some((8, 2)))")]
    #[admin(max_digits = 8, decimal_places = 2)]
    amount: Decimal,
    #[sea_orm(column_type = "Decimal(Some((8, 2)))", nullable)]
    #[admin(max_digits = 8, decimal_places = 2)]
    optional_amount: Option<Decimal>,
    #[admin(choices = "open:Open,closed:Closed")]
    state: State,
    data: Json,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

fn main() {
    assert_eq!(Model::META.fields.len(), 8);
}
