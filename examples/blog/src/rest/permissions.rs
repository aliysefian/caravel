//! Who may do what with posts through the REST API.
//!
//! * Reading is public, but see `PostResource::scope`: callers without the admin's `view` grant only ever
//!   see published posts.
//! * Writing (create, update, patch, delete, publish) needs the admin's grants for the `posts` model
//!   (`add` / `change` / `delete`), or a superuser: the same grants that govern the admin UI.

use caravel_rest::permission::{Access, ModelPermissions, Permission};

pub struct PublicReadGrantedWrite;

impl Permission for PublicReadGrantedWrite {
    fn allows(&self, a: &Access<'_>) -> bool {
        a.operation.is_safe() || ModelPermissions.allows(a)
    }

    fn describe(&self) -> String {
        "public read (published posts only unless you hold the `view` grant); writes need the model grants"
            .into()
    }
}
