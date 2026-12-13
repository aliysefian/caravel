//! The `Note` model: the demo for row-level permissions (ADR-0020).
//!
//! A note belongs to one admin user (`owner_id`). The row policy below is the
//! single definition of "who may see a note": its owner, and superusers only.
//! It backs both the admin adapter (`SeaAdapter::with_row_policy`) and the
//! REST resource's `ModelResource::scope`, so the two can never disagree.

use caravel_orm::{AdminModel, JsonMap, RowCaller, RowOp, RowPolicy, ValidationErrors};
use sea_orm::entity::prelude::*;
use sea_orm::query::Condition;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, AdminModel, serde::Serialize)]
#[sea_orm(table_name = "blog_notes")]
#[admin(name = "Note", slug = "notes")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    /// The admin user id of the note's owner. Set by staff through the admin,
    /// or by the caller through REST; the row policy decides visibility.
    #[admin(filterable, min = 1)]
    pub owner_id: i32,
    #[admin(text, blank)]
    pub body: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

/// Rows visible to `user_id`: only their own. Superusers bypass every policy
/// (handled by the adapter before the policy is consulted); an anonymous
/// caller's id is `-1`, which matches no row — fail closed.
pub fn owner_condition(user_id: i64) -> Condition {
    Column::OwnerId.eq(user_id as i32).into()
}

/// The application-supplied row policy for notes: owner-only, for reads and
/// writes alike. A hidden row is indistinguishable from a missing one (404).
/// On create, a non-superuser may only create notes they own: any other
/// `owner_id` is a 422 on `owner_id` (superusers bypass the hook and may create
/// notes for anyone).
pub struct NoteOwnerPolicy;

impl RowPolicy for NoteOwnerPolicy {
    fn condition(&self, caller: &RowCaller, _op: RowOp) -> Option<Condition> {
        if caller.is_superuser { None } else { Some(owner_condition(caller.user_id)) }
    }

    fn on_create(&self, caller: &RowCaller, values: &mut JsonMap) -> Result<(), ValidationErrors> {
        match values.get("owner_id").and_then(|v| v.as_i64()) {
            Some(owner) if owner == caller.user_id => Ok(()),
            _ => {
                let mut errors = ValidationErrors::new();
                errors.add("owner_id", "You can only create notes that you own.");
                Err(errors)
            }
        }
    }
}
