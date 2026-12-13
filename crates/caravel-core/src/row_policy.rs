//! Row-level permission hooks (ADR-0020).
//!
//! Grants answer "may this user do *action* on *model*". A row policy answers
//! "may this user touch *this row*". Policies are application code: the
//! framework threads a [`RowCaller`] through every row-touching
//! [`ModelAdapter`](crate::ModelAdapter) method and asks the configured policy
//! for a SeaORM condition; `None` means unrestricted.

use sea_orm::query::Condition;

/// Whether an adapter call reads existing rows or mutates them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowOp {
    /// `list`, `export`, `get`, `get_in`, `lookup`.
    Read,
    /// `update`, `update_in`, `delete`, `delete_in`.
    Write,
}

/// Who a row-touching call is on behalf of. The framework builds it from the
/// authenticated session; a superuser caller bypasses every policy (the same
/// guarantee model-level grants give).
#[derive(Debug, Clone)]
pub struct RowCaller {
    pub is_superuser: bool,
    pub user_id: i64,
    pub username: String,
}

impl RowCaller {
    pub fn new(is_superuser: bool, user_id: i64, username: impl Into<String>) -> Self {
        Self { is_superuser, user_id, username: username.into() }
    }

    /// No user behind the call (library use, scripts, migrations). Fail-closed:
    /// a policy that restricts rows should treat an anonymous caller as
    /// unprivileged, which it is — `user_id` never matches a real row owner.
    pub fn anonymous() -> Self {
        Self { is_superuser: false, user_id: -1, username: String::new() }
    }
}

/// An application-supplied row-level rule. Implement it for your model and give
/// it to the adapter: `SeaAdapter::new(db).with_row_policy(Arc::new(MyPolicy))`.
/// The same policy can also back a REST resource's `ModelResource::scope`.
pub trait RowPolicy: Send + Sync + 'static {
    /// The condition restricting rows for this caller and operation, or `None`
    /// for unrestricted. Conditions are combined with AND against the query's
    /// own filters; hidden rows are indistinguishable from missing ones.
    fn condition(&self, caller: &RowCaller, op: RowOp) -> Option<Condition>;
}
