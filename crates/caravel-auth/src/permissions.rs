//! Per-user, per-model permissions.
//!
//! A *superuser* may do everything, including reading the audit log. Anyone else
//! can do only what has been explicitly granted: `(model slug, action)` pairs.
//! Actions are independent (`add` does not imply `view`); a model the user cannot
//! `view` is hidden from discovery and, unless they hold the requested action,
//! answers 404 rather than 403 so its existence is not revealed.

use std::collections::{BTreeMap, BTreeSet};

use sea_orm::entity::prelude::*;
use sea_orm::{ActiveValue::Set, DatabaseConnection, QueryFilter, TransactionTrait};

use crate::auth::user;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Action {
    View,
    Add,
    Change,
    Delete,
}

impl Action {
    pub const ALL: [Action; 4] = [Action::View, Action::Add, Action::Change, Action::Delete];

    pub fn as_str(self) -> &'static str {
        match self {
            Action::View => "view",
            Action::Add => "add",
            Action::Change => "change",
            Action::Delete => "delete",
        }
    }

    pub fn parse(s: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|a| a.as_str() == s)
    }

    /// `"all"` or a comma-separated list such as `"view,change"`.
    pub fn parse_list(s: &str) -> Result<Vec<Action>, String> {
        if s == "all" {
            return Ok(Action::ALL.to_vec());
        }
        let mut out = BTreeSet::new();
        for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            out.insert(Action::parse(part).ok_or_else(|| {
                format!("unknown action '{part}' (expected view, add, change, delete or all)")
            })?);
        }
        if out.is_empty() {
            return Err("no actions given".into());
        }
        Ok(out.into_iter().collect())
    }
}

pub mod entity {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "admin_permissions")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        pub user_id: i32,
        pub model_slug: String,
        pub action: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

/// What one user may do. Loaded from the database on every request, so a grant
/// or revoke takes effect immediately.
#[derive(Debug, Clone, Default)]
pub struct Permissions {
    superuser: bool,
    grants: BTreeMap<String, BTreeSet<Action>>,
}

impl Permissions {
    pub fn allows(&self, slug: &str, action: Action) -> bool {
        self.superuser || self.grants.get(slug).is_some_and(|a| a.contains(&action))
    }

    /// Explicit `(model slug, action)` grants (superuser status is separate).
    pub fn grants(&self) -> impl Iterator<Item = (&str, Action)> {
        self.grants.iter().flat_map(|(slug, actions)| actions.iter().map(move |a| (slug.as_str(), *a)))
    }

    pub fn is_superuser(&self) -> bool {
        self.superuser
    }

    pub fn actions_for(&self, slug: &str) -> Vec<&'static str> {
        Action::ALL.into_iter().filter(|a| self.allows(slug, *a)).map(Action::as_str).collect()
    }

    pub fn from_parts(superuser: bool, grants: impl IntoIterator<Item = (String, Action)>) -> Self {
        let mut map: BTreeMap<String, BTreeSet<Action>> = BTreeMap::new();
        for (slug, a) in grants {
            map.entry(slug).or_default().insert(a);
        }
        Self { superuser, grants: map }
    }
}

/// The single seam where permissions are assembled (ADR-0020): superuser flag,
/// direct grants and the union of the member groups' grants are merged here, so
/// every enforcement point inherits group grants unchanged. Permissions are loaded
/// per request, so a group change takes effect on the caller's very next request.
pub async fn load(db: &DatabaseConnection, u: &user::Model) -> Result<Permissions, DbErr> {
    let mut grants: Vec<(String, Action)> = entity::Entity::find()
        .filter(entity::Column::UserId.eq(u.id))
        .all(db)
        .await?
        .into_iter()
        .filter_map(|r| Action::parse(&r.action).map(|a| (r.model_slug, a)))
        .collect();
    // Group grants are queried only when membership is non-empty (inside
    // `provenance_for_member`), so a user with no groups costs one extra query
    // at most.
    grants.extend(
        crate::groups::provenance_for_member(db, u.id)
            .await?
            .into_iter()
            .map(|(slug, _group, action)| (slug, action)),
    );
    Ok(Permissions::from_parts(u.is_superuser, grants))
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PermissionError {
    #[error("no such user '{0}'")]
    NoSuchUser(String),
    #[error("model slug must be 1-100 characters of [a-z0-9_-]")]
    BadSlug,
    #[error("database error: {0}")]
    Db(#[from] DbErr),
}

async fn find_user(db: &impl ConnectionTrait, username: &str) -> Result<user::Model, PermissionError> {
    user::Entity::find()
        .filter(user::Column::Username.eq(username))
        .one(db)
        .await?
        .ok_or_else(|| PermissionError::NoSuchUser(username.to_owned()))
}

pub(crate) fn check_slug(slug: &str) -> Result<(), PermissionError> {
    let ok = !slug.is_empty()
        && slug.len() <= 100
        && slug.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if ok { Ok(()) } else { Err(PermissionError::BadSlug) }
}

/// Grant actions on a model. Idempotent; returns the actions newly added.
pub async fn grant(
    db: &DatabaseConnection,
    username: &str,
    slug: &str,
    actions: &[Action],
) -> Result<Vec<Action>, PermissionError> {
    check_slug(slug)?;
    let txn = db.begin().await?;
    let u = find_user(&txn, username).await?;
    let existing: BTreeSet<String> = entity::Entity::find()
        .filter(entity::Column::UserId.eq(u.id))
        .filter(entity::Column::ModelSlug.eq(slug))
        .all(&txn)
        .await?
        .into_iter()
        .map(|r| r.action)
        .collect();
    let mut added = vec![];
    for a in actions {
        if !existing.contains(a.as_str()) {
            entity::ActiveModel {
                user_id: Set(u.id),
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

/// Remove granted actions on a model. Returns how many rows were removed.
pub async fn revoke(
    db: &DatabaseConnection,
    username: &str,
    slug: &str,
    actions: &[Action],
) -> Result<u64, PermissionError> {
    check_slug(slug)?;
    let u = find_user(db, username).await?;
    let names: Vec<&str> = actions.iter().map(|a| a.as_str()).collect();
    let res = entity::Entity::delete_many()
        .filter(entity::Column::UserId.eq(u.id))
        .filter(entity::Column::ModelSlug.eq(slug))
        .filter(entity::Column::Action.is_in(names))
        .exec(db)
        .await?;
    Ok(res.rows_affected)
}

/// `(is_superuser, [(slug, action, via)])` for display. `via: None` is a direct
/// grant; `Some(names)` comes from group membership (several groups grant the same
/// pair only when more than one does — names joined with `", "`).
pub async fn describe(
    db: &DatabaseConnection,
    username: &str,
) -> Result<(bool, Vec<(String, Action, Option<String>)>), PermissionError> {
    let u = find_user(db, username).await?;
    let direct: BTreeSet<(String, Action)> = entity::Entity::find()
        .filter(entity::Column::UserId.eq(u.id))
        .all(db)
        .await?
        .into_iter()
        .filter_map(|r| Action::parse(&r.action).map(|a| (r.model_slug, a)))
        .collect();
    let mut via: BTreeMap<(String, Action), BTreeSet<String>> = BTreeMap::new();
    for (slug, group, action) in crate::groups::provenance_for_member(db, u.id).await? {
        via.entry((slug, action)).or_default().insert(group);
    }
    // A pair granted directly and through a group shows as direct: it would hold
    // without the group, so the group is not its source.
    let mut rows: Vec<(String, Action, Option<String>)> =
        direct.into_iter().map(|(slug, action)| (slug, action, None)).collect();
    for ((slug, action), groups) in via {
        if rows.iter().any(|(s, a, _)| s == &slug && a == &action) {
            continue;
        }
        let mut names: Vec<String> = groups.into_iter().collect();
        names.sort();
        rows.push((slug, action, Some(names.join(", "))));
    }
    rows.sort();
    Ok((u.is_superuser, rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_action_lists() {
        assert_eq!(Action::parse_list("all").unwrap().len(), 4);
        assert_eq!(Action::parse_list("view, change").unwrap(), vec![Action::View, Action::Change]);
        assert!(Action::parse_list("view,destroy").is_err());
        assert!(Action::parse_list("").is_err());
    }

    #[test]
    fn grants_are_independent_and_superuser_is_total() {
        let p = Permissions::from_parts(false, [("posts".to_owned(), Action::Add)]);
        assert!(p.allows("posts", Action::Add));
        assert!(!p.allows("posts", Action::View), "add does not imply view");
        assert!(!p.allows("other", Action::Add));
        assert_eq!(p.actions_for("posts"), ["add"]);
        let su = Permissions::from_parts(true, []);
        assert!(Action::ALL.into_iter().all(|a| su.allows("anything", a)));
    }
}
