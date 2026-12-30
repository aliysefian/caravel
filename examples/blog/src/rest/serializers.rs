//! Request and response DTOs. The model is never serialized to clients directly.
//!
//! Note what is *absent*: `published` is not writable through create/update/patch. A post becomes published
//! only through the `publish` action, so a client cannot publish by adding a field to a PATCH body (and
//! unknown fields are refused anyway).

use caravel_rest::validate::check;
use caravel_rest::{Patch, Validate, ValidationErrors};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::note;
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
    /// Address of the cover image. Change it with `PUT` or `DELETE /posts/{id}/cover`.
    #[schema(read_only, example = "/media/posts/cover/2026/12/0123456789abcdef0123456789abcdef-sunset.png")]
    pub cover: Option<String>,
    /// Whether `GET /posts/{id}/attachment` has a file.
    #[schema(read_only)]
    pub has_attachment: bool,
}

impl From<&post::Model> for PostResponse {
    fn from(m: &post::Model) -> Self {
        Self {
            id: m.id,
            title: m.title.clone(),
            content: m.content.clone(),
            published: m.published,
            cover: m.cover.as_ref().map(|key| format!("{}/{key}", crate::MEDIA_URL)),
            has_attachment: m.attachment.is_some(),
        }
    }
}

// ----- notes (row-level permissions demo, ADR-0020) -----

/// Notes are owner-only rows: `NoteResource::scope` hides every note whose
/// `owner_id` is not the caller's (superusers see all). Ownership is assigned
/// once, at creation: `owner_id` is deliberately absent from update/patch, so
/// notes cannot be transferred through the API (staff can via the admin).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NoteCreate {
    #[schema(minimum = 1, example = 1)]
    pub owner_id: i32,
    pub body: String,
}

impl Validate for NoteCreate {
    fn validate(&self, e: &mut ValidationErrors) {
        if self.owner_id < 1 {
            e.add("owner_id", "A value less than 1 is not a valid user id.");
        }
    }
}

/// `PUT`: full replacement of the writable fields. `owner_id` is not writable.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NoteUpdate {
    pub body: String,
}

impl Validate for NoteUpdate {
    fn validate(&self, _e: &mut ValidationErrors) {
        // `body` is free text: the same rule the admin applies (`text, blank`).
    }
}

/// `PATCH`: absent fields are left alone; `body` is not nullable.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NotePatch {
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub body: Patch<String>,
}

impl Validate for NotePatch {
    fn validate(&self, e: &mut ValidationErrors) {
        if self.body.is_null() {
            e.add("body", "This field may not be null.");
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct NoteResponse {
    #[schema(read_only)]
    pub id: i32,
    #[schema(read_only)]
    pub owner_id: i32,
    pub body: String,
}

impl From<&note::Model> for NoteResponse {
    fn from(m: &note::Model) -> Self {
        Self { id: m.id, owner_id: m.owner_id, body: m.body.clone() }
    }
}
