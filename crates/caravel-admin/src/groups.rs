//! Groups: named bundles of grants, owned by the admin (ADR-0020).
//!
//! A group holds exactly the vocabulary of a direct grant — `(model slug, action)`
//! pairs over the same four actions — so it cannot confer superuser, cannot add
//! actions and cannot outlive its deletions. A member's effective permissions are
//! superuser ∪ direct ∪ the union of the groups they belong to; the merge happens
//! in [`permissions::load`](crate::permissions), the single place permissions are
//! assembled, so every enforcement point (the admin's `model()` guard, REST's
//! `ModelPermissions`) inherits group grants unchanged. Permissions are loaded per
//! request, so a group change takes effect on the caller's very next request.
//!
//! `delete_group` removes memberships and grant rows explicitly, in one
//! transaction, rather than relying on foreign-key cascades: SQLite does not
//! enforce them unless a connection enables them, and the framework must behave
//! identically on both backends.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use sea_orm::entity::prelude::*;
use sea_orm::{ActiveValue::Set, DatabaseConnection, QueryFilter, TransactionTrait};

use crate::auth::{self, user};
use crate::permissions::Action;

#[derive(Debug, thiserror::Error)]
pub enum GroupError {
    #[error("no such group '{0}'")]
    NoSuchGroup(String),
    #[error("no such user '{0}'")]
    NoSuchUser(String),
    /// Group names follow the model-slug rule: 1-100 chars of `[a-z0-9_-]`.
    #[error("group name must be 1-100 characters of [a-z0-9_-]")]
    BadName,
    #[error("group '{0}' already exists")]
    Duplicate(String),
    #[error("database error: {0}")]
    Db(#[from] DbErr),
}

// The three tables are separate `DeriveEntityModel` structs; each needs its own
// module because the derive generates a `Column` enum named after the module.
pub(crate) mod group_entity {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "admin_groups")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        #[sea_orm(unique)]
        pub name: String,
        pub created_at: i64,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod group_permission_entity {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "admin_group_permissions")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        pub group_id: i32,
        pub model_slug: String,
        pub action: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod user_group_entity {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "admin_user_groups")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        pub user_id: i32,
        pub group_id: i32,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

fn check_name(name: &str) -> Result<(), GroupError> {
    crate::permissions::check_slug(name).map_err(|_| GroupError::BadName)
}

async fn find_group(db: &impl ConnectionTrait, name: &str) -> Result<group_entity::Model, GroupError> {
    group_entity::Entity::find()
        .filter(group_entity::Column::Name.eq(name))
        .one(db)
        .await?
        .ok_or_else(|| GroupError::NoSuchGroup(name.to_owned()))
}

async fn find_user(db: &impl ConnectionTrait, username: &str) -> Result<user::Model, GroupError> {
    user::Entity::find()
        .filter(user::Column::Username.eq(username))
        .one(db)
        .await?
        .ok_or_else(|| GroupError::NoSuchUser(username.to_owned()))
}

/// Create a group. The name must follow the model-slug rule; a duplicate name is
/// rejected (the unique index is the final authority).
pub async fn create_group(db: &DatabaseConnection, name: &str) -> Result<(), GroupError> {
    create_group_in(db, name).await.map(|_| ())
}

/// [`create_group`] on any connection or transaction, returning the row.
pub(crate) async fn create_group_in(
    db: &impl ConnectionTrait,
    name: &str,
) -> Result<group_entity::Model, GroupError> {
    check_name(name)?;
    if find_group(db, name).await.is_ok() {
        return Err(GroupError::Duplicate(name.to_owned()));
    }
    let row = group_entity::ActiveModel {
        name: Set(name.to_owned()),
        created_at: Set(auth::now()),
        ..Default::default()
    }
    .insert(db)
    .await
    .map_err(|e| match e.sql_err() {
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => GroupError::Duplicate(name.to_owned()),
        _ => GroupError::Db(e),
    })?;
    Ok(row)
}

/// Delete a group with its memberships and its grant rows, explicitly, in one
/// transaction. No foreign-key cascade is relied on: both backends must behave
/// identically, and SQLite does not enforce FKs by default.
pub async fn delete_group(db: &DatabaseConnection, name: &str) -> Result<(), GroupError> {
    let g = find_group(db, name).await?;
    let txn = db.begin().await?;
    delete_group_in(&txn, g.id).await?;
    txn.commit().await?;
    Ok(())
}

/// Delete a group's memberships, grant rows and the group itself on the given
/// transaction (the caller commits). Explicit, cascade-free (see module docs).
pub(crate) async fn delete_group_in(txn: &impl ConnectionTrait, group_id: i32) -> Result<(), DbErr> {
    user_group_entity::Entity::delete_many()
        .filter(user_group_entity::Column::GroupId.eq(group_id))
        .exec(txn)
        .await?;
    group_permission_entity::Entity::delete_many()
        .filter(group_permission_entity::Column::GroupId.eq(group_id))
        .exec(txn)
        .await?;
    group_entity::Entity::delete_by_id(group_id).exec(txn).await?;
    Ok(())
}

/// All groups, oldest first.
pub(crate) async fn list_groups(db: &impl ConnectionTrait) -> Result<Vec<group_entity::Model>, DbErr> {
    use sea_orm::QueryOrder;
    group_entity::Entity::find().order_by_asc(group_entity::Column::Id).all(db).await
}

pub(crate) async fn group_by_id(
    db: &impl ConnectionTrait,
    id: i32,
) -> Result<Option<group_entity::Model>, DbErr> {
    group_entity::Entity::find_by_id(id).one(db).await
}

/// The JSON view of a group used by the admin API: identity, grants (sorted by
/// model then action) and members (sorted by id). The ETag is computed over it,
/// so any grant or membership change invalidates a previously fetched version.
pub(crate) async fn group_details(
    db: &impl ConnectionTrait,
    g: &group_entity::Model,
) -> Result<Value, DbErr> {
    let mut grants: Vec<(String, String)> = group_permission_entity::Entity::find()
        .filter(group_permission_entity::Column::GroupId.eq(g.id))
        .all(db)
        .await?
        .into_iter()
        .map(|r| (r.model_slug, r.action))
        .collect();
    grants.sort();
    let member_ids: Vec<i32> = user_group_entity::Entity::find()
        .filter(user_group_entity::Column::GroupId.eq(g.id))
        .all(db)
        .await?
        .into_iter()
        .map(|m| m.user_id)
        .collect();
    let mut members: Vec<(i32, String)> = if member_ids.is_empty() {
        vec![]
    } else {
        user::Entity::find()
            .filter(user::Column::Id.is_in(member_ids))
            .all(db)
            .await?
            .into_iter()
            .map(|u| (u.id, u.username))
            .collect()
    };
    members.sort();
    Ok(json!({
        "id": g.id,
        "name": g.name,
        "created_at": g.created_at,
        "grants": grants.into_iter().map(|(m, a)| json!({"model": m, "action": a})).collect::<Vec<_>>(),
        "members": members.into_iter().map(|(id, u)| json!({"id": id, "username": u})).collect::<Vec<_>>(),
    }))
}

/// Replace a group's grants and memberships atomically on the given transaction.
/// The caller validates the vocabulary (registered models, known actions, existing
/// users) and commits.
pub(crate) async fn replace_grants_and_members(
    txn: &impl ConnectionTrait,
    group_id: i32,
    grants: &BTreeSet<(String, Action)>,
    members: &BTreeSet<i32>,
) -> Result<(), DbErr> {
    group_permission_entity::Entity::delete_many()
        .filter(group_permission_entity::Column::GroupId.eq(group_id))
        .exec(txn)
        .await?;
    for (slug, action) in grants {
        group_permission_entity::ActiveModel {
            group_id: Set(group_id),
            model_slug: Set(slug.clone()),
            action: Set(action.as_str().to_owned()),
            ..Default::default()
        }
        .insert(txn)
        .await?;
    }
    user_group_entity::Entity::delete_many()
        .filter(user_group_entity::Column::GroupId.eq(group_id))
        .exec(txn)
        .await?;
    for user_id in members {
        user_group_entity::ActiveModel {
            user_id: Set(*user_id),
            group_id: Set(group_id),
            ..Default::default()
        }
        .insert(txn)
        .await?;
    }
    Ok(())
}

/// Grant actions on a model to a group. Idempotent; returns the actions newly
/// added. The slug must satisfy the model-slug rule; whether the project actually
/// registers that model is the CLI's call (`check_model`).
pub async fn grant(
    db: &DatabaseConnection,
    group: &str,
    slug: &str,
    actions: &[Action],
) -> Result<Vec<Action>, GroupError> {
    crate::permissions::check_slug(slug).map_err(|_| GroupError::BadName)?;
    let g = find_group(db, group).await?;
    let txn = db.begin().await?;
    let existing: BTreeSet<String> = group_permission_entity::Entity::find()
        .filter(group_permission_entity::Column::GroupId.eq(g.id))
        .filter(group_permission_entity::Column::ModelSlug.eq(slug))
        .all(&txn)
        .await?
        .into_iter()
        .map(|r| r.action)
        .collect();
    let mut added = vec![];
    for a in actions {
        if !existing.contains(a.as_str()) {
            group_permission_entity::ActiveModel {
                group_id: Set(g.id),
                model_slug: Set(slug.to_owned()),
                action: Set(a.as_str().to_owned()),
                ..Default::default()
            }
            .insert(&txn)
            .await?;
            added.push(*a);
        }
    }
    txn.commit().await?;
    Ok(added)
}

/// Remove granted actions on a model from a group. Returns how many rows were
/// removed.
pub async fn revoke(
    db: &DatabaseConnection,
    group: &str,
    slug: &str,
    actions: &[Action],
) -> Result<u64, GroupError> {
    crate::permissions::check_slug(slug).map_err(|_| GroupError::BadName)?;
    let g = find_group(db, group).await?;
    let names: Vec<&str> = actions.iter().map(|a| a.as_str()).collect();
    let res = group_permission_entity::Entity::delete_many()
        .filter(group_permission_entity::Column::GroupId.eq(g.id))
        .filter(group_permission_entity::Column::ModelSlug.eq(slug))
        .filter(group_permission_entity::Column::Action.is_in(names))
        .exec(db)
        .await?;
    Ok(res.rows_affected)
}

/// Add a user to a group. Idempotent; returns whether the membership was created.
pub async fn add_member(db: &DatabaseConnection, username: &str, group: &str) -> Result<bool, GroupError> {
    let u = find_user(db, username).await?;
    let g = find_group(db, group).await?;
    let already = user_group_entity::Entity::find()
        .filter(user_group_entity::Column::UserId.eq(u.id))
        .filter(user_group_entity::Column::GroupId.eq(g.id))
        .one(db)
        .await?
        .is_some();
    if already {
        return Ok(false);
    }
    user_group_entity::ActiveModel { user_id: Set(u.id), group_id: Set(g.id), ..Default::default() }
        .insert(db)
        .await?;
    Ok(true)
}

/// Remove a user from a group. Returns how many memberships were removed.
pub async fn remove_member(db: &DatabaseConnection, username: &str, group: &str) -> Result<u64, GroupError> {
    let u = find_user(db, username).await?;
    let g = find_group(db, group).await?;
    let res = user_group_entity::Entity::delete_many()
        .filter(user_group_entity::Column::UserId.eq(u.id))
        .filter(user_group_entity::Column::GroupId.eq(g.id))
        .exec(db)
        .await?;
    Ok(res.rows_affected)
}

/// `(model slug, group name, action)` for every grant a user gets through group
/// membership. Group grants are queried only when membership is non-empty, so the
/// common case (no groups) costs one membership query per request.
pub(crate) async fn provenance_for_member(
    db: &DatabaseConnection,
    user_id: i32,
) -> Result<Vec<(String, String, Action)>, DbErr> {
    let group_ids: Vec<i32> = user_group_entity::Entity::find()
        .filter(user_group_entity::Column::UserId.eq(user_id))
        .all(db)
        .await?
        .into_iter()
        .map(|m| m.group_id)
        .collect();
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    let names: BTreeMap<i32, String> = group_entity::Entity::find()
        .filter(group_entity::Column::Id.is_in(group_ids.clone()))
        .all(db)
        .await?
        .into_iter()
        .map(|g| (g.id, g.name))
        .collect();
    let mut out = vec![];
    for row in group_permission_entity::Entity::find()
        .filter(group_permission_entity::Column::GroupId.is_in(group_ids))
        .all(db)
        .await?
    {
        // A membership row whose group vanished cannot exist (delete_group is
        // transactional); fall back to empty only if it ever did.
        let group = names.get(&row.group_id).cloned().unwrap_or_default();
        if let Some(action) = Action::parse(&row.action) {
            out.push((row.model_slug, group, action));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_names_follow_the_model_slug_rule() {
        assert!(check_name("editors").is_ok());
        assert!(check_name("a1_b-c").is_ok());
        assert!(check_name(&"x".repeat(100)).is_ok());
        assert!(check_name("").is_err(), "empty");
        assert!(check_name(&"x".repeat(101)).is_err(), "too long");
        assert!(check_name("Editors").is_err(), "uppercase");
        assert!(check_name("ed itors").is_err(), "space");
        assert!(check_name("éditors").is_err(), "non-ascii");
    }
}
