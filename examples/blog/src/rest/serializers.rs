//! Request and response DTOs. The model is never serialized to clients directly.
//!
//! Note what is *absent*: `published` is not writable through create/update/patch. A post becomes published
//! only through the `publish` action, so a client cannot publish by adding a field to a PATCH body (and
//! unknown fields are refused anyway).

use caravel_rest::validate::check;
use caravel_rest::{Patch, Validate, ValidationErrors};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::post;

pub const TITLE_MAX: usize = 200;

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PostCreate {
    #[schema(max_length = 200, example = "Hello, world")]
    pub title: String,
    pub content: String,
}

impl Validate for PostCreate {
    fn validate(&self, e: &mut ValidationErrors) {
        check::not_blank(e, "title", &self.title);
        check::max_chars(e, "title", &self.title, TITLE_MAX);
    }
}

/// `PUT`: full replacement of the writable fields.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PostUpdate {
    #[schema(max_length = 200)]
    pub title: String,
    pub content: String,
}

impl Validate for PostUpdate {
    fn validate(&self, e: &mut ValidationErrors) {
        check::not_blank(e, "title", &self.title);
        check::max_chars(e, "title", &self.title, TITLE_MAX);
    }
}

/// `PATCH`: absent fields are left alone; neither column is nullable, so an explicit `null` is an error.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PostPatch {
    #[serde(default)]
    #[schema(value_type = Option<String>, max_length = 200)]
    pub title: Patch<String>,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub content: Patch<String>,
}

impl Validate for PostPatch {
    fn validate(&self, e: &mut ValidationErrors) {
        match &self.title {
            Patch::Null => e.add("title", "This field may not be null."),
            Patch::Value(t) => {
                check::not_blank(e, "title", t);
                check::max_chars(e, "title", t, TITLE_MAX);
            }
            Patch::Missing => {}
        }
        if self.content.is_null() {
            e.add("content", "This field may not be null.");
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PostResponse {
    #[schema(read_only)]
    pub id: i32,
    pub title: String,
    pub content: String,
    #[schema(read_only)]
    pub published: bool,
}

impl From<&post::Model> for PostResponse {
    fn from(m: &post::Model) -> Self {
        Self { id: m.id, title: m.title.clone(), content: m.content.clone(), published: m.published }
    }
}
