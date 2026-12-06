//! `#[derive(AdminModel)]`.
//!
//! The derive is *composed with* SeaORM's `DeriveEntityModel`; it does not
//! replace it (see ADR-0003). It generates an `impl ::caravel_orm::AdminModel`
//! containing static metadata, a JSON view, a column-name lookup and a typed
//! JSON → `ActiveModel` applier. It expects the SeaORM-conventional siblings
//! `Entity`, `Column` and `ActiveModel` to be in scope.
//!
//! This crate deliberately depends on no Caravel runtime crate: the output
//! only names paths under `::caravel_orm`.

use proc_macro::TokenStream;

mod expand;

/// See the crate documentation and `docs/models.md` for the attribute reference.
#[proc_macro_derive(AdminModel, attributes(admin))]
pub fn derive_admin_model(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as syn::DeriveInput);
    expand::expand(input).unwrap_or_else(syn::Error::into_compile_error).into()
}
