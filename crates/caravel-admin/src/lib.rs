//! The Caravel admin: an explicit model registry, a JSON API driven by model
//! metadata, administrator authentication, and the embedded React UI.
//!
//! Nothing is exposed automatically: only models passed to
//! [`AdminSite::register`] appear.

mod accounts;
mod api;
mod assets;
pub mod audit;
pub mod auth;
mod config;
mod export;
mod group_api;
pub mod groups;
mod maintenance;
mod migration;
pub mod openapi;
pub mod permissions;
mod session;
mod site;

pub use api::if_match;
pub use assets::Assets;
pub use caravel_core::JsonMap;
pub use config::AdminConfig;
pub use maintenance::{prune_audit_log, purge_expired_sessions};
pub use migration::migrations;
pub use session::{AdminAuditSink, Authed, SessionAuthenticator};
pub use site::{AdminSite, AdminState, RegisterError, RegisteredModel};
