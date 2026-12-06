//! The Caravel admin: an explicit model registry, a JSON API driven by model
//! metadata, administrator authentication, and the embedded React UI.
//!
//! Nothing is exposed automatically: only models passed to
//! [`AdminSite::register`] appear.

mod api;
mod assets;
pub mod audit;
pub mod auth;
mod config;
mod migration;
pub mod permissions;
mod session;
mod site;

pub use assets::Assets;
pub use caravel_core::JsonMap;
pub use config::AdminConfig;
pub use migration::migrations;
pub use site::{AdminSite, RegisterError};
