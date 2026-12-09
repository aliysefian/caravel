//! Server-side validation of request DTOs, and the three-state PATCH value.

use caravel_core::ValidationErrors;
use serde::{Deserialize, Deserializer};

/// Implemented by request DTOs. Runs after deserialization; messages are keyed by the DTO's field names.
///
/// Validation is deliberately plain code over [`ValidationErrors`] (shared with the admin) instead of a
/// second validation framework; see ADR-0015.
pub trait Validate {
    fn validate(&self, errors: &mut ValidationErrors);
}

/// A DTO without validation rules beyond its types (e.g. an action with no body).
impl Validate for () {
    fn validate(&self, _: &mut ValidationErrors) {}
}

/// Run [`Validate`] and turn the collected messages into a `Result`.
pub fn run<T: Validate>(value: &T) -> Result<(), ValidationErrors> {
    let mut errors = ValidationErrors::new();
    value.validate(&mut errors);
    errors.into_result()
}

/// Small checks that cover the common cases. Lengths count characters, not bytes.
pub mod check {
    use caravel_core::ValidationErrors;

    pub fn not_blank(errors: &mut ValidationErrors, field: &str, value: &str) {
        if value.trim().is_empty() {
            errors.add(field, "This field may not be blank.");
        }
    }

    pub fn max_chars(errors: &mut ValidationErrors, field: &str, value: &str, max: usize) {
        if value.chars().count() > max {
            errors.add(field, format!("Ensure this field has no more than {max} characters."));
        }
    }

    pub fn min_chars(errors: &mut ValidationErrors, field: &str, value: &str, min: usize) {
        if value.chars().count() < min {
            errors.add(field, format!("Ensure this field has at least {min} characters."));
        }
    }

    pub fn range(errors: &mut ValidationErrors, field: &str, value: i64, min: i64, max: i64) {
        if value < min || value > max {
            errors.add(field, format!("Ensure this value is between {min} and {max}."));
        }
    }
}

/// A PATCH field: **absent**, explicitly **`null`**, or a **value**. `Option<T>` cannot tell the first two apart.
///
/// Declare the field with `#[serde(default)]` so that absence becomes [`Patch::Missing`], and document it with
/// `#[schema(value_type = Option<T>)]` (utoipa cannot see through a custom wrapper type):
///
/// ```
/// # use caravel_rest::Patch;
/// #[derive(serde::Deserialize, utoipa::ToSchema)]
/// struct PostPatch {
///     #[serde(default)]
///     #[schema(value_type = Option<String>)]
///     title: Patch<String>,
///     #[serde(default)]
///     #[schema(value_type = Option<String>)]
///     subtitle: Patch<String>, // nullable column: `null` clears it
/// }
/// let p: PostPatch = serde_json::from_str(r#"{"subtitle": null}"#).unwrap();
/// assert!(p.title.is_missing());
/// assert!(p.subtitle.is_null());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Patch<T> {
    #[default]
    Missing,
    Null,
    Value(T),
}

impl<T> Patch<T> {
    pub fn is_missing(&self) -> bool {
        matches!(self, Patch::Missing)
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Patch::Null)
    }

    pub fn value(&self) -> Option<&T> {
        match self {
            Patch::Value(v) => Some(v),
            _ => None,
        }
    }

    /// For a **non-nullable** column: `Some(v)` when a value was supplied. `null` is reported through
    /// `errors` (it can never be applied) and yields `None`, as does an absent field.
    pub fn required_value(self, errors: &mut ValidationErrors, field: &str) -> Option<T> {
        match self {
            Patch::Value(v) => Some(v),
            Patch::Null => {
                errors.add(field, "This field may not be null.");
                None
            }
            Patch::Missing => None,
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Patch<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Option::<T>::deserialize(d)? {
            Some(v) => Patch::Value(v),
            None => Patch::Null,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct P {
        #[serde(default)]
        a: Patch<String>,
        #[serde(default)]
        b: Patch<i64>,
        #[serde(default)]
        c: Patch<String>,
    }

    #[test]
    fn missing_null_value_are_distinct() {
        let p: P = serde_json::from_str(r#"{"b": null, "c": "x"}"#).unwrap();
        assert!(p.a.is_missing());
        assert!(p.b.is_null());
        assert_eq!(p.c, Patch::Value("x".to_owned()));
    }

    #[test]
    fn wrong_type_is_an_error_not_missing() {
        assert!(serde_json::from_str::<P>(r#"{"b": "nope"}"#).is_err());
    }

    #[test]
    fn null_on_required_field_is_reported() {
        let mut e = ValidationErrors::new();
        assert_eq!(Patch::<String>::Null.required_value(&mut e, "title"), None);
        assert_eq!(e.get("title").unwrap()[0], "This field may not be null.");
        assert_eq!(Patch::Value(1).required_value(&mut e, "n"), Some(1));
        assert_eq!(Patch::<i32>::Missing.required_value(&mut e, "m"), None);
        assert!(e.get("m").is_none());
    }

    #[test]
    fn checks() {
        let mut e = ValidationErrors::new();
        check::max_chars(&mut e, "t", "ééé", 3);
        check::not_blank(&mut e, "b", "   ");
        check::range(&mut e, "r", 5, 1, 4);
        assert!(e.get("t").is_none());
        assert!(e.get("b").is_some() && e.get("r").is_some());
    }
}
