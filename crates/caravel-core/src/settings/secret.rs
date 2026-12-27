use std::fmt;

use serde::{Deserialize, Deserializer};

/// A string that must not end up in logs, error messages or API responses.
///
/// `Debug` and `Display` print a fixed placeholder, and reading the content takes an explicit
/// [`Secret::expose`]. It does not implement `Serialize`, so a struct holding one cannot be returned
/// from an endpoint by accident:
///
/// ```compile_fail,E0277
/// let secret = caravel_core::settings::Secret::from("s3cret");
/// serde_json::to_string(&secret).unwrap();
/// ```
///
/// The memory is not wiped on drop.
#[derive(Clone, Default)]
pub struct Secret(String);

impl Secret {
    /// The content. Keep the result out of anything that is logged or serialized.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<String> for Secret {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for Secret {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self)
    }
}
