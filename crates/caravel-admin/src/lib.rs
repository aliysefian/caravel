//! The Caravel admin: an explicit model registry, a JSON API driven by model
//! metadata, administrator authentication, and the embedded React UI.
//!
//! Nothing is exposed automatically: only models passed to
//! [`AdminSite::register`] appear.
//!
//! Identity itself (accounts, sessions, grants, groups, bearer tokens, password
//! reset tokens) lives in `caravel-auth` (ADR-0021); this crate consumes it and
//! re-exports the modules ([`auth`], [`permissions`], [`groups`], [`tokens`],
//! [`resets`], [`migrations`]) so existing projects keep compiling.

mod accounts;
mod api;
mod assets;
pub mod audit;
mod config;
mod export;
mod group_api;
mod maintenance;
pub mod openapi;
mod reset_api;
mod session;
mod session_api;
mod site;
mod token_api;

pub use api::if_match;
pub use assets::Assets;
pub use caravel_auth::{auth, groups, migrations, permissions, resets, tokens};
pub use caravel_core::JsonMap;
pub use config::AdminConfig;
pub use maintenance::{prune_audit_log, purge_expired_sessions};
pub use session::{AdminAuditSink, Authed, CompositeAuthenticator, SessionAuthenticator};
pub use site::{AdminSite, AdminState, RegisterError, RegisteredModel};
