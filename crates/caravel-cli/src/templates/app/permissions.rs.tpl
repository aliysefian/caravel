//! Access policy for the `{{slug}}` REST API.
//!
//! This one lets any signed-in user read and requires the admin's model grants (`add`, `change`, `delete`)
//! to write. Replace it with `caravel_rest::permission::AllowAny` etc. only deliberately: the default
//! (when a resource does not override `permission`) is the admin's grants for reads *and* writes.

use caravel_rest::permission::{Access, ModelPermissions, Permission};

pub struct SignedInReadGrantedWrite;

impl Permission for SignedInReadGrantedWrite {
    fn allows(&self, a: &Access<'_>) -> bool {
        (a.operation.is_safe() && a.principal.is_some()) || ModelPermissions.allows(a)
    }

    fn describe(&self) -> String {
        "signed-in read; writes need the model grants".into()
    }
}
