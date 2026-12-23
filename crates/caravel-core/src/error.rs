use std::collections::BTreeMap;

use serde::Serialize;

/// Field-keyed validation messages. Serialises as `{"field": ["msg", ...]}`;
/// errors not tied to a field are stored under `"__all__"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ValidationErrors(BTreeMap<String, Vec<String>>);

impl ValidationErrors {
    pub const NON_FIELD: &'static str = "__all__";

    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, field: &str, message: impl Into<String>) {
        self.0.entry(field.to_owned()).or_default().push(message.into());
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, field: &str) -> Option<&[String]> {
        self.0.get(field).map(Vec::as_slice)
    }

    pub fn fields(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub fn extend(&mut self, other: Self) {
        for (field, messages) in other.0 {
            self.0.entry(field).or_default().extend(messages);
        }
    }

    /// `Ok(())` when empty, otherwise `Err(self)`.
    pub fn into_result(self) -> Result<(), Self> {
        if self.is_empty() { Ok(()) } else { Err(self) }
    }
}

/// Failure of a CRUD operation. Variants map to HTTP statuses in the admin.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AdapterError {
    #[error("validation failed")]
    Validation(ValidationErrors),
    #[error("record not found")]
    NotFound,
    /// Malformed request that is not a per-field validation problem
    /// (unknown sort column, bad page number, ...).
    #[error("bad request: {0}")]
    BadRequest(String),
    /// The record changed (or was replaced) since the caller read it: the
    /// supplied ETag no longer matches. Nothing was written.
    #[error("record was modified by someone else")]
    Conflict,
    /// Unexpected backend failure. The message is for logs only and must never
    /// be shown to clients.
    #[error("internal error: {0}")]
    Internal(String),
}

impl From<ValidationErrors> for AdapterError {
    fn from(v: ValidationErrors) -> Self {
        AdapterError::Validation(v)
    }
}
