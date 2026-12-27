//! Contracts that let REST (or any other API crate) share the admin's accounts, sessions, grants and
//! audit log **without depending on the admin crate**.
//!
//! The admin implements [`Authenticator`] and [`AuditSink`] (`AdminSite::authenticator` /
//! `AdminSite::audit_sink`); an API crate only sees these traits and the plain-data [`Principal`].

use std::collections::BTreeSet;
use std::fmt;

use async_trait::async_trait;
use axum::http::request::Parts;

use crate::ApiError;

/// An authenticated, active user and what they may do. Resources and actions are plain strings
/// (`"posts"`, `"view" | "add" | "change" | "delete"`) so this type does not depend on the admin.
///
/// Equality compares who the caller is and what they may do, not the session's CSRF token; `Debug` never prints it.
#[derive(Clone)]
pub struct Principal {
    pub id: i64,
    pub username: String,
    pub is_superuser: bool,
    grants: BTreeSet<(String, String)>,
    csrf_token: Option<String>,
}

impl Principal {
    pub fn new(
        id: i64,
        username: impl Into<String>,
        is_superuser: bool,
        grants: impl IntoIterator<Item = (String, String)>,
    ) -> Self {
        Self {
            id,
            username: username.into(),
            is_superuser,
            grants: grants.into_iter().collect(),
            csrf_token: None,
        }
    }

    /// Attach the CSRF token of the caller's session. For [`Authenticator`]s that authenticate a cookie;
    /// callers who present a credential explicitly (bearer tokens) have none.
    pub fn with_csrf_token(mut self, token: impl Into<String>) -> Self {
        self.csrf_token = Some(token.into());
        self
    }

    /// The CSRF token of the caller's own session, for the hidden field of an HTML form. A secret: render it
    /// only into an uncacheable response to this caller, never into a URL or a log.
    pub fn csrf_token(&self) -> Option<&str> {
        self.csrf_token.as_deref()
    }

    /// Superusers may do everything; anyone else only what was explicitly granted.
    pub fn can(&self, resource: &str, action: &str) -> bool {
        self.is_superuser || self.grants.iter().any(|(r, a)| r == resource && a == action)
    }
}

impl fmt::Debug for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Principal")
            .field("id", &self.id)
            .field("username", &self.username)
            .field("is_superuser", &self.is_superuser)
            .field("grants", &self.grants)
            .finish_non_exhaustive()
    }
}

impl PartialEq for Principal {
    fn eq(&self, other: &Self) -> bool {
        (self.id, &self.username, self.is_superuser, &self.grants)
            == (other.id, &other.username, other.is_superuser, &other.grants)
    }
}

impl Eq for Principal {}

/// Resolves the caller of a request.
///
/// * `Ok(None)` — no credentials were presented (anonymous).
/// * `Ok(Some(_))` — valid credentials of an active user.
/// * `Err(_)` — credentials were presented but are invalid, **or** a cookie-authenticated unsafe request
///   failed its CSRF / `Origin` check. Implementations must perform the CSRF check themselves.
#[async_trait]
pub trait Authenticator: Send + Sync {
    async fn authenticate(&self, parts: &Parts) -> Result<Option<Principal>, ApiError>;

    /// Whether `Authorization: Bearer` credentials are accepted. Documentation only: the REST framework's
    /// OpenAPI document offers the scheme exactly when this is `true`.
    fn accepts_bearer(&self) -> bool {
        false
    }
}

/// One audit entry, as written by API crates.
#[derive(Debug, Clone)]
pub struct AuditEvent {
    pub actor_id: Option<i64>,
    pub actor: String,
    /// `"create"`, `"update"`, `"delete"` or a custom action name.
    pub event: String,
    pub resource: Option<String>,
    pub object_id: Option<i64>,
    pub detail: Option<serde_json::Value>,
}

/// Where audit entries go. Transactional writes fail closed if the sink cannot join the write.
#[async_trait]
pub trait AuditSink: Send + Sync {
    async fn record(&self, event: AuditEvent);
    async fn record_in_transaction(
        &self,
        _: &sea_orm::DatabaseTransaction,
        _: AuditEvent,
    ) -> Result<(), String> {
        Err("audit sink does not support transactional writes".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_are_exact() {
        let p = Principal::new(1, "u", false, [("posts".into(), "view".into())]);
        assert!(p.can("posts", "view"));
        assert!(!p.can("posts", "change"));
        assert!(!p.can("users", "view"));
        assert!(Principal::new(2, "root", true, []).can("anything", "delete"));
    }

    #[test]
    fn the_csrf_token_is_not_part_of_debug_output_or_equality() {
        let plain = Principal::new(1, "u", false, [("posts".into(), "view".into())]);
        assert_eq!(plain.csrf_token(), None);
        let with = plain.clone().with_csrf_token("s3cret-token");
        assert_eq!(with.csrf_token(), Some("s3cret-token"));
        assert_eq!(with, plain);
        for shown in [format!("{with:?}"), format!("{with:#?}"), format!("{:?}", Some(&with))] {
            assert!(shown.contains("\"u\"") && !shown.contains("s3cret-token"), "{shown}");
        }
    }
}
