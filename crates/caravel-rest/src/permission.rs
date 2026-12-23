//! Permission policies. They run **before** any body is parsed or any row is read.
//!
//! * Unauthenticated + denied → 401; authenticated + denied → 403.
//! * Object-level checks and query scoping live on the resource (`ModelResource::scope` /
//!   `object_permission`), because they need the typed model.

use caravel_http::Principal;

/// What the caller is trying to do. Drives both policies and the model grant that is required.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Operation {
    List,
    Retrieve,
    Create,
    /// `PUT`
    Update,
    /// `PATCH`
    PartialUpdate,
    Destroy,
    /// A custom action. `grant` is the model grant it needs; `safe` actions never change state.
    Custom {
        name: &'static str,
        grant: Grant,
        safe: bool,
    },
}

/// The admin's four model grants, shared by admin and REST.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Grant {
    View,
    Add,
    Change,
    Delete,
}

impl Grant {
    pub fn as_str(self) -> &'static str {
        match self {
            Grant::View => "view",
            Grant::Add => "add",
            Grant::Change => "change",
            Grant::Delete => "delete",
        }
    }
}

impl Operation {
    /// Does not change state (`GET`-like).
    pub fn is_safe(self) -> bool {
        match self {
            Operation::List | Operation::Retrieve => true,
            Operation::Custom { safe, .. } => safe,
            _ => false,
        }
    }

    pub fn grant(self) -> Grant {
        match self {
            Operation::List | Operation::Retrieve => Grant::View,
            Operation::Create => Grant::Add,
            Operation::Update | Operation::PartialUpdate => Grant::Change,
            Operation::Destroy => Grant::Delete,
            Operation::Custom { grant, .. } => grant,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Operation::List => "list",
            Operation::Retrieve => "retrieve",
            Operation::Create => "create",
            Operation::Update => "update",
            Operation::PartialUpdate => "partial_update",
            Operation::Destroy => "destroy",
            Operation::Custom { name, .. } => name,
        }
    }
}

/// Everything a policy may look at.
pub struct Access<'a> {
    pub principal: Option<&'a Principal>,
    /// The resource's slug (the admin's model slug).
    pub resource: &'a str,
    pub operation: Operation,
}

/// A policy: `true` allows. Implement it for your own rules; policies are plain values behind `Arc<dyn _>`.
pub trait Permission: Send + Sync {
    fn allows(&self, access: &Access<'_>) -> bool;

    /// Short name for documentation (shown in the OpenAPI operation description).
    fn describe(&self) -> String;
}

/// Anyone, including anonymous callers. **Never** the default.
pub struct AllowAny;
impl Permission for AllowAny {
    fn allows(&self, _: &Access<'_>) -> bool {
        true
    }
    fn describe(&self) -> String {
        "public".into()
    }
}

/// Any authenticated, active user.
pub struct IsAuthenticated;
impl Permission for IsAuthenticated {
    fn allows(&self, a: &Access<'_>) -> bool {
        a.principal.is_some()
    }
    fn describe(&self) -> String {
        "any signed-in user".into()
    }
}

/// Superusers only.
pub struct IsAdmin;
impl Permission for IsAdmin {
    fn allows(&self, a: &Access<'_>) -> bool {
        a.principal.is_some_and(|p| p.is_superuser)
    }
    fn describe(&self) -> String {
        "superuser".into()
    }
}

/// Safe operations for everyone (anonymous included); everything else for superusers.
pub struct IsAdminOrReadOnly;
impl Permission for IsAdminOrReadOnly {
    fn allows(&self, a: &Access<'_>) -> bool {
        a.operation.is_safe() || a.principal.is_some_and(|p| p.is_superuser)
    }
    fn describe(&self) -> String {
        "public read; superuser write".into()
    }
}

/// The admin's per-model grants: `view` for reads, `add`/`change`/`delete` for writes (a custom action
/// declares which). Superusers pass. **This is the default for every resource**, so a new endpoint is
/// closed to everyone who has not been granted access in the admin's permission system.
pub struct ModelPermissions;
impl Permission for ModelPermissions {
    fn allows(&self, a: &Access<'_>) -> bool {
        a.principal.is_some_and(|p| p.can(a.resource, a.operation.grant().as_str()))
    }
    fn describe(&self) -> String {
        "model grant (view/add/change/delete) or superuser".into()
    }
}

/// All policies must allow.
pub struct All(pub Vec<Box<dyn Permission>>);
impl Permission for All {
    fn allows(&self, a: &Access<'_>) -> bool {
        self.0.iter().all(|p| p.allows(a))
    }
    fn describe(&self) -> String {
        self.0.iter().map(|p| p.describe()).collect::<Vec<_>>().join(" and ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(grants: &[(&str, &str)]) -> Principal {
        Principal::new(1, "u", false, grants.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())))
    }

    fn access<'a>(p: Option<&'a Principal>, op: Operation) -> Access<'a> {
        Access { principal: p, resource: "posts", operation: op }
    }

    #[test]
    fn builtin_policies() {
        let anon = None;
        let viewer = user(&[("posts", "view")]);
        let root = Principal::new(2, "r", true, []);
        for (policy, op, a, v, r) in [
            (&AllowAny as &dyn Permission, Operation::Create, true, true, true),
            (&IsAuthenticated, Operation::List, false, true, true),
            (&IsAdmin, Operation::List, false, false, true),
            (&IsAdminOrReadOnly, Operation::List, true, true, true),
            (&IsAdminOrReadOnly, Operation::Create, false, false, true),
            (&ModelPermissions, Operation::List, false, true, true),
            (&ModelPermissions, Operation::Destroy, false, false, true),
        ] {
            assert_eq!(policy.allows(&access(anon, op)), a, "{} anon {op:?}", policy.describe());
            assert_eq!(policy.allows(&access(Some(&viewer), op)), v, "{} viewer {op:?}", policy.describe());
            assert_eq!(policy.allows(&access(Some(&root), op)), r, "{} root {op:?}", policy.describe());
        }
    }

    #[test]
    fn custom_action_uses_its_declared_grant() {
        let editor = user(&[("posts", "change")]);
        let publish = Operation::Custom { name: "publish", grant: Grant::Change, safe: false };
        assert!(ModelPermissions.allows(&access(Some(&editor), publish)));
        assert!(!ModelPermissions.allows(&access(Some(&editor), Operation::Destroy)));
        assert!(!publish.is_safe());
    }
}
