//! Audit log of administrative activity.
//!
//! Recorded: logins (success and failure), logouts, record create/update/delete
//! (with field values), user creation and permission changes (from the CLI).
//! Never recorded: passwords, session tokens, CSRF tokens.
//!
//! Admin and REST model CRUD and account changes write the row in the same transaction.
//! Login/logout and CLI changes are still best-effort; see `docs/security.md`.

use std::collections::BTreeSet;

use sea_orm::entity::prelude::*;
use sea_orm::{
    ActiveValue::Set, Condition, ConnectionTrait, DatabaseConnection, PaginatorTrait, QueryOrder, QuerySelect,
};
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
pub(crate) const MAX_USERNAME_CHARS: usize = 150;
/// The other two filterable columns' widths; nothing longer can be stored.
pub(crate) const MAX_MODEL_CHARS: usize = 100;
pub(crate) const MAX_EVENT_CHARS: usize = 40;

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

/// The filters of `GET /audit`. Every field is optional; the ones given are combined with AND.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Query {
    pub page: u64,
    pub per_page: u64,
    username: Option<String>,
    model: Option<String>,
    event: Option<String>,
    /// Unix seconds, both inclusive.
    from: Option<i64>,
    to: Option<i64>,
}

impl Query {
    /// Parse the query string. The parameters below are the whole allowlist: an unknown, repeated, empty,
    /// overlong or malformed one is an error, never ignored.
    pub(crate) fn parse(pairs: Vec<(String, String)>) -> Result<Self, String> {
        let mut q = Self {
            page: 1,
            per_page: caravel_core::DEFAULT_PER_PAGE,
            username: None,
            model: None,
            event: None,
            from: None,
            to: None,
        };
        let mut seen = BTreeSet::new();
        for (name, value) in pairs {
            match name.as_str() {
                "page" => q.page = positive(&name, &value, u64::MAX)?,
                "per_page" => q.per_page = positive(&name, &value, caravel_core::MAX_PER_PAGE)?,
                "username" => q.username = Some(text(&name, value.clone(), MAX_USERNAME_CHARS)?),
                "model" => q.model = Some(text(&name, value.clone(), MAX_MODEL_CHARS)?),
                "event" => q.event = Some(text(&name, value.clone(), MAX_EVENT_CHARS)?),
                "from" | "to" => {
                    let at = DateTimeWithTimeZone::parse_from_rfc3339(&value).map_err(|_| {
                        format!(
                            "{name} must be an RFC 3339 time with an offset, such as 2026-01-31T09:00:00Z"
                        )
                    })?;
                    // Entries carry whole seconds: the first one at or after `from`, the last one at or before `to`.
                    if name == "from" {
                        q.from = Some(at.timestamp() + i64::from(at.timestamp_subsec_nanos() > 0));
                    } else {
                        q.to = Some(at.timestamp());
                    }
                }
                _ => {
                    return Err("unknown query parameter; the audit log supports page, per_page, username, \
                                model, event, from and to"
                        .into());
                }
            }
            if !seen.insert(name.clone()) {
                return Err(format!("{name} may be supplied only once"));
            }
        }
        if q.from.zip(q.to).is_some_and(|(from, to)| from > to) {
            return Err("from must not be later than to".into());
        }
        Ok(q)
    }

    fn condition(&self) -> Condition {
        use entity::Column;
        Condition::all()
            .add_option(self.username.as_deref().map(|v| Column::Username.eq(v)))
            .add_option(self.model.as_deref().map(|v| Column::ModelSlug.eq(v)))
            .add_option(self.event.as_deref().map(|v| Column::Event.eq(v)))
            .add_option(self.from.map(|v| Column::At.gte(v)))
            .add_option(self.to.map(|v| Column::At.lte(v)))
    }
}

fn positive(name: &str, value: &str, max: u64) -> Result<u64, String> {
    value
        .parse()
        .ok()
        .filter(|n| (1..=max).contains(n))
        .ok_or_else(|| format!("{name} must be a positive integer within range"))
}

/// Control characters are refused rather than searched for: PostgreSQL cannot even be asked about a NUL.
fn text(name: &str, value: String, max: usize) -> Result<String, String> {
    if value.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(format!("{name} must be 1 to {max} characters without control characters"));
    }
    Ok(value)
}

/// One page, newest first, and the number of entries matching the filters. `None`: the page number is beyond
/// what the database can address.
pub(crate) async fn list(
    db: &DatabaseConnection,
    query: &Query,
) -> Result<Option<(Vec<entity::Model>, u64)>, DbErr> {
    let Some(offset) = (query.page - 1).checked_mul(query.per_page).filter(|o| *o <= i64::MAX as u64) else {
        return Ok(None);
    };
    let select = entity::Entity::find().filter(query.condition());
    let total = select.clone().count(db).await?;
    let rows = select.order_by_desc(entity::Column::Id).limit(query.per_page).offset(offset).all(db).await?;
    Ok(Some((rows, total)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(items: &[(&str, &str)]) -> Result<Query, String> {
        Query::parse(items.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect())
    }

    #[test]
    fn time_bounds_are_inclusive_whole_seconds_in_any_offset() {
        let q = parse(&[("from", "1970-01-01T00:00:10Z"), ("to", "1970-01-01T01:00:20+01:00")]).unwrap();
        assert_eq!((q.from, q.to), (Some(10), Some(20)));
        // An entry stamped 10 is not at or after 10.5, and one stamped 20 is at or before 20.5.
        let q = parse(&[("from", "1970-01-01T00:00:10.5Z"), ("to", "1970-01-01T00:00:20.5Z")]).unwrap();
        assert_eq!((q.from, q.to), (Some(11), Some(20)));
    }

    #[test]
    fn lengths_are_counted_in_characters() {
        assert!(parse(&[("username", &"é".repeat(MAX_USERNAME_CHARS))]).is_ok());
        assert!(parse(&[("username", &"é".repeat(MAX_USERNAME_CHARS + 1))]).is_err());
    }
}
