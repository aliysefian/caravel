//! Request and response DTOs. Only fields listed here can be written or read through the REST API.

use caravel_rest::validate::check;
use caravel_rest::{Patch, Validate, ValidationErrors};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::models;

const TITLE_MAX: usize = 200;

fn title_rules(e: &mut ValidationErrors, title: &str) {
    check::not_blank(e, "title", title);
    check::max_chars(e, "title", title, TITLE_MAX);
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct {{Model}}Create {
    #[schema(max_length = 200)]
    pub title: String,
    #[serde(default)]
    pub body: String,
}

impl Validate for {{Model}}Create {
    fn validate(&self, e: &mut ValidationErrors) {
        title_rules(e, &self.title);
    }
}

/// `PUT`: every writable field.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct {{Model}}Update {
    #[schema(max_length = 200)]
    pub title: String,
    pub body: String,
    pub done: bool,
}

impl Validate for {{Model}}Update {
    fn validate(&self, e: &mut ValidationErrors) {
        title_rules(e, &self.title);
    }
}

/// `PATCH`: absent fields are left alone; `null` is refused because no column is nullable.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct {{Model}}Patch {
    #[serde(default)]
    #[schema(value_type = Option<String>, max_length = 200)]
    pub title: Patch<String>,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub body: Patch<String>,
    #[serde(default)]
    #[schema(value_type = Option<bool>)]
    pub done: Patch<bool>,
}

impl Validate for {{Model}}Patch {
    fn validate(&self, e: &mut ValidationErrors) {
        for (field, null) in [("title", self.title.is_null()), ("body", self.body.is_null()), ("done", self.done.is_null())] {
            if null {
                e.add(field, "This field may not be null.");
            }
        }
        if let Some(t) = self.title.value() {
            title_rules(e, t);
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct {{Model}}Response {
    #[schema(read_only)]
    pub id: i32,
    pub title: String,
    pub body: String,
    pub done: bool,
}

impl From<&models::Model> for {{Model}}Response {
    fn from(m: &models::Model) -> Self {
        Self { id: m.id, title: m.title.clone(), body: m.body.clone(), done: m.done }
    }
}
