//! SeaORM integration for Caravel.
//!
//! * [`AdminModel`] — implemented by `#[derive(AdminModel)]` on a SeaORM
//!   `Model`; provides metadata and typed JSON conversion.
//! * [`SeaAdapter`] — generic, typed CRUD that implements the type-erased
//!   [`ModelAdapter`] trait from `caravel-core`.
//! * [`connect`] — SQLite connection with safe defaults.

mod adapter;
mod connection;
mod schema_check;
pub mod testing;
pub use connection::{connect, connect_with_pool};
pub use schema_check::{
    ColumnSchema, TableConstraints, TableRule, TableRuleKind, TableSchema, check_schema, check_table_rules,
    inspect_table, inspect_table_rules,
};

pub use adapter::{SeaAdapter, is_foreign_key_violation, unchanged, validate_candidate};

pub use caravel_core::{
    AdapterError, ChoiceMeta, FieldKind, FieldMeta, ForeignKeyMeta, JsonMap, ListQuery, ModelAdapter,
    ModelMeta, Page, PayloadMode, Record, RowCaller, RowOp, RowPolicy, ValidationErrors, etag,
    validate_payload, validate_record,
};
/// Derive macro; same name as the trait below (different namespace), like serde.
pub use caravel_macros::AdminModel;
pub use sea_orm;
pub use serde_json;

use sea_orm::{ActiveModelTrait, EntityTrait};

/// Implemented by `#[derive(AdminModel)]`. Do not implement by hand: the derive
/// is what keeps `META`, the column lookup and the JSON conversion consistent.
pub trait AdminModel: Sized + Send + Sync + 'static {
    type Entity: EntityTrait<Model = Self>;

    const META: ModelMeta;

    /// Render as a JSON object keyed by field name.
    fn to_record(&self) -> JsonMap;

    /// Render values currently present in an active model. Used to validate the
    /// complete candidate row after application hooks and PATCH merging.
    fn active_record(active: &<Self::Entity as EntityTrait>::ActiveModel) -> JsonMap;

    /// Run custom field hooks and model-level `clean` against a candidate row.
    fn run_validators(values: &JsonMap, errors: &mut ValidationErrors);

    /// Resolve a field name to its column. Only names from `META.fields`.
    fn column_by_name(name: &str) -> Option<<Self::Entity as EntityTrait>::Column>;

    fn pk_column() -> <Self::Entity as EntityTrait>::Column;

    /// Parse an admin URL identifier into the model's concrete SeaORM value.
    fn parse_pk(raw: &str) -> Option<sea_orm::Value>;

    /// Populate framework-managed values before an insert.
    fn prepare_create<A>(active: &mut A)
    where
        A: ActiveModelTrait<Entity = Self::Entity>;

    /// Copy already-validated JSON values into `active` with type checking.
    fn apply(
        active: &mut <Self::Entity as EntityTrait>::ActiveModel,
        values: &JsonMap,
    ) -> Result<(), ValidationErrors>;
}
