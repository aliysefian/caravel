//! Audit log of administrative activity.
//!
//! Recorded: logins (success and failure), logouts, record create/update/delete
//! (with field values), user creation and permission changes (from the CLI).
//! Never recorded: passwords, session tokens, CSRF tokens.
//!
//! Limitation (documented in `docs/security.md`): the audit row is written *after*
//! the change commits, in a separate statement. If that insert fails the failure is
//! logged but the change stands, so the log is best-effort rather than transactional.

use sea_orm::entity::prelude::*;
use sea_orm::{ActiveValue::Set, ConnectionTrait, DatabaseConnection, PaginatorTrait, QueryOrder};
use serde::Serialize;
use serde_json::{Value, json};

use crate::auth::now;

pub mod entity {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize)]
    #[sea_orm(table_name = "admin_audit_log")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        pub at: i64,
        pub user_id: Option<i32>,
        pub username: String,
        pub event: String,
        pub model_slug: Option<String>,
        pub record_id: Option<i64>,
        pub detail: Option<String>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

/// Who did it. `user_id` is `None` for the command line and failed logins.
pub struct Actor<'a> {
    pub user_id: Option<i32>,
    pub username: &'a str,
}

/// Longest string value kept in audit detail; longer ones are cut and marked.
const MAX_VALUE_CHARS: usize = 1000;
/// Usernames come from unauthenticated input on failed logins.
const MAX_USERNAME_CHARS: usize = 150;

pub(crate) fn clip(v: &Value) -> Value {
    match v {
        Value::String(s) if s.chars().count() > MAX_VALUE_CHARS => {
            let cut: String = s.chars().take(MAX_VALUE_CHARS).collect();
            Value::String(format!("{cut}…[truncated, {} chars total]", s.chars().count()))
        }
        other => other.clone(),
    }
}

/// `{field: {"from": old, "to": new}}` for the fields that differ.
pub(crate) fn diff(before: &crate::JsonMap, after: &crate::JsonMap) -> Value {
    let mut out = serde_json::Map::new();
    for (k, new) in after {
        let old = before.get(k).unwrap_or(&Value::Null);
        if old != new {
            out.insert(k.clone(), json!({ "from": clip(old), "to": clip(new) }));
        }
    }
    Value::Object(out)
}

pub(crate) fn clip_record(r: &crate::JsonMap) -> Value {
    Value::Object(r.iter().map(|(k, v)| (k.clone(), clip(v))).collect())
}

/// Append an entry, reporting failure to the caller. Use this inside a transaction that must not commit
/// without the entry.
pub(crate) async fn try_record<C: ConnectionTrait>(
    db: &C,
    actor: Actor<'_>,
    event: &str,
    model_slug: Option<&str>,
    record_id: Option<i64>,
    detail: Option<Value>,
) -> Result<(), DbErr> {
    entity::ActiveModel {
        at: Set(now()),
        user_id: Set(actor.user_id),
        username: Set(actor.username.chars().take(MAX_USERNAME_CHARS).collect()),
        event: Set(event.to_owned()),
        model_slug: Set(model_slug.map(str::to_owned)),
        record_id: Set(record_id),
        detail: Set(detail.map(|d| d.to_string())),
        ..Default::default()
    }
    .insert(db)
    .await
    .map(|_| ())
}

/// Append an entry. Failures are logged, never propagated: the caller's change
/// has already happened.
pub async fn record(
    db: &DatabaseConnection,
    actor: Actor<'_>,
    event: &str,
    model_slug: Option<&str>,
    record_id: Option<i64>,
    detail: Option<Value>,
) {
    if let Err(e) = try_record(db, actor, event, model_slug, record_id, detail).await {
        tracing::error!(error = %e, event, "failed to write audit log entry");
    }
}

/// Newest first.
pub(crate) async fn list(
    db: &DatabaseConnection,
    page: u64,
    per_page: u64,
) -> Result<(Vec<entity::Model>, u64), DbErr> {
    let paginator = entity::Entity::find().order_by_desc(entity::Column::Id).paginate(db, per_page);
    let total = paginator.num_items().await?;
    Ok((paginator.fetch_page(page.saturating_sub(1)).await?, total))
}
