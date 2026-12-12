use caravel_orm::{AdminModel, sea_orm::entity::prelude::*};

fn validate_amount(value: &Decimal) -> Result<(), &'static str> {
    if value.is_zero() { Err("Amount may not be zero.") } else { Ok(()) }
}

fn clean(values: &caravel_orm::JsonMap, errors: &mut caravel_orm::ValidationErrors) {
    if values.get("data").is_some_and(|value| value.is_null()) {
        errors.add("data", "Data is required.");
    }
}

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
#[admin(name = "Extended", slug = "extended", clean = "clean")]
struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    id: Uuid,
    #[admin(min = "2026-01-01", max = "2026-12-31")]
    date: Date,
    time: ChronoTime,
    at: DateTimeUtc,
    #[sea_orm(column_type = "Decimal(Some((8, 2)))")]
    #[admin(max_digits = 8, decimal_places = 2, min = 0, max = 1000, validator = "validate_amount")]
    amount: Decimal,
    #[sea_orm(column_type = "Decimal(Some((8, 2)))", nullable)]
    #[admin(max_digits = 8, decimal_places = 2)]
    optional_amount: Option<Decimal>,
    #[admin(choices = "open:Open,closed:Closed")]
    state: State,
    #[admin(max_length = 20, pattern = "^[a-z]+$")]
    code: String,
    data: Json,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

fn main() {
    assert_eq!(Model::META.fields.len(), 9);
}
