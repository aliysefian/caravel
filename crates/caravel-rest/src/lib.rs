//! Native REST framework for Caravel.
//!
//! * [`RestRouter`]: one registration mechanism for HTTP routes and OpenAPI operations.
//! * Function-based views: plain Axum handlers with [`Caller`] and [`Body`] extractors.
//! * [`views`]: generic views (`ListApiView`, ...). [`ViewSet`]: a `ModelViewSet` over a [`ModelResource`].
//! * [`actions`]: custom actions. [`query`]: pagination, filtering, ordering, search.
//! * [`related`]: explicit, allowlisted related-object expansion with batched serialization.
//! * Errors are RFC 9457 Problem Details ([`RestError`]).
//!
//! See `docs/rest-framework.md` for the guide and the list of what is *not* implemented.

pub mod actions;
pub mod context;
mod doc;
pub mod error;
mod files;
mod negotiation;
pub mod permission;
pub mod query;
pub mod related;
pub mod router;
pub mod schema;
pub mod validate;
pub mod views;
pub mod viewset;

pub use actions::{ActionCall, ActionRoute, ActionSpec, Input, NoContent, NoInput, Reply, Scope};
pub use context::{Body, Caller, RestServices};
pub use error::{Problem, RestError};
pub use permission::{Grant, Operation, Permission};
pub use related::{IncludeSet, IncludeSpec};
pub use router::{
    BuildError, DocsAccess, DocsConfig, RestApi, RestConfig, RestRouter, RouteLimit, TrailingSlash,
};
pub use validate::{Patch, Validate};
pub use viewset::{Ctx, Handle, IfMatch, ModelResource, Operations, ViewSet};

/// Re-exported so applications name the same versions the framework uses.
pub use caravel_core::ValidationErrors;
pub use utoipa;

/// Put `#[caravel_rest::async_trait]` on a `ModelResource` impl that overrides one of the async hooks.
pub use async_trait::async_trait;
