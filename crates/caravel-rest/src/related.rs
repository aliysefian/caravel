//! Explicit, allowlisted expansion of related objects in REST responses.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::RestError;
use crate::query::{Params, query_param};

pub const MAX_INCLUDES: usize = 8;
pub const MAX_INCLUDE_NAME_CHARS: usize = 64;
pub const MAX_INCLUDE_VALUE_CHARS: usize = 512;

/// Related response fields requested by the client through `?include=a,b`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IncludeSet(BTreeSet<&'static str>);

impl IncludeSet {
    pub fn contains(&self, name: &str) -> bool {
        self.0.contains(name)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The related response fields a resource explicitly permits clients to expand.
#[derive(Debug, Clone, Default)]
pub struct IncludeSpec {
    allowed: Vec<&'static str>,
}

impl IncludeSpec {
    /// No related fields may be expanded.
    pub const fn closed() -> Self {
        Self { allowed: Vec::new() }
    }

    /// Allow these response fields in `?include=`.
    ///
    /// Names are application configuration, so invalid or duplicate names fail at registration.
    pub fn allow(fields: &[&'static str]) -> Self {
        assert!(fields.len() <= MAX_INCLUDES, "at most {MAX_INCLUDES} related fields may be exposed");
        let mut allowed = Vec::with_capacity(fields.len());
        for field in fields {
            assert!(valid_name(field), "invalid related field name '{field}'");
            assert!(!allowed.contains(field), "duplicate related field name '{field}'");
            allowed.push(*field);
        }
        Self { allowed }
    }

    pub(crate) fn parse(&self, params: &mut Params) -> Result<IncludeSet, RestError> {
        let Some(raw) = params.take("include") else { return Ok(IncludeSet::default()) };
        if raw.is_empty() {
            return Err(RestError::invalid("include must name at least one related field."));
        }
        if raw.chars().count() > MAX_INCLUDE_VALUE_CHARS {
            return Err(RestError::invalid(format!(
                "include is limited to {MAX_INCLUDE_VALUE_CHARS} characters."
            )));
        }
        let mut selected = BTreeSet::new();
        for name in raw.split(',') {
            if name.is_empty() || name.chars().count() > MAX_INCLUDE_NAME_CHARS || !valid_name(name) {
                return Err(RestError::invalid("include contains an invalid related field name."));
            }
            let Some(allowed) = self.allowed.iter().find(|allowed| **allowed == name) else {
                return Err(RestError::invalid(format!(
                    "Related field '{}' cannot be included.",
                    truncate(name)
                )));
            };
            if !selected.insert(*allowed) {
                return Err(RestError::invalid(format!(
                    "Related field '{}' was included more than once.",
                    truncate(name)
                )));
            }
            if selected.len() > MAX_INCLUDES {
                return Err(RestError::invalid(format!(
                    "At most {MAX_INCLUDES} related fields may be included."
                )));
            }
        }
        Ok(IncludeSet(selected))
    }

    pub(crate) fn openapi_parameter(&self) -> Option<Value> {
        if self.allowed.is_empty() {
            return None;
        }
        Some(query_param(
            "include",
            &format!(
                "Comma-separated related response fields to expand. Allowed: {}. Expansion is read-only; writes use explicit scalar id fields.",
                self.allowed.join(", ")
            ),
            json!({
                "type": "string",
                "maxLength": MAX_INCLUDE_VALUE_CHARS,
                "example": self.allowed[0],
            }),
        ))
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_INCLUDE_NAME_CHARS
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn truncate(name: &str) -> String {
    name.chars().take(MAX_INCLUDE_NAME_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "duplicate related field")]
    fn configuration_rejects_duplicates() {
        IncludeSpec::allow(&["author", "author"]);
    }
}
