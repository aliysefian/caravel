//! Server-rendered HTML outside the admin (ADR-0024): embedded templates, pages and forms.
//!
//! * [`Templates`]: MiniJinja, embedded in the binary, escaped by default, an undefined variable is an error.
//! * [`StaticFiles`]: files embedded in the binary, served under names that contain a hash of their content.
//! * [`Web`]: templates plus the application's `Authenticator`; put it in the router's state.
//! * [`Visitor`]: extractor for the caller of a page; the only way to create a [`Page`].
//! * [`AccountPages`]: sign-in, sign-out and password recovery with the application's own templates.
//! * [`Form`]: extractor for a `POST`ed form, implemented for types with a hand-written [`FromForm`].
//!
//! Like all routes outside the admin, page routes must be wrapped in [`caravel_http::apply_base_layers`], which adds
//! the Content-Security-Policy and the other security headers. The guide is `docs/web.md`.

mod accounts;
mod error;
mod form;
mod page;
mod static_files;
mod templates;

/// The guide's examples are compiled by `cargo test`.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/web.md")]
mod guide {}

pub use accounts::AccountPages;
pub use error::PageError;
pub use form::{CSRF_FIELD, Form, FormData, FormField, FormView, FromForm, MAX_FORM_FIELDS};
pub use page::{Page, Visitor, Web, see_other};
/// For `#[derive(caravel_web::rust_embed::RustEmbed)]` with `#[crate_path = "caravel_web::rust_embed"]`.
pub use rust_embed;
pub use static_files::{StaticFileError, StaticFiles};
pub use templates::{TemplateError, Templates};
