//! Building OpenAPI operations. Operations are assembled as JSON (the OpenAPI wire format) and parsed into
//! `utoipa`'s typed `Operation`, so the framework does not depend on builder method names across
//! `utoipa` versions, and a malformed operation fails at registration, not at request time.

use axum::http::StatusCode;
use serde_json::{Map, Value, json};
use utoipa::openapi::path::Operation;

use crate::permission::{Operation as Op, Permission};

pub(crate) struct OpDoc {
    pub tag: String,
    pub id: String,
    pub summary: String,
    pub description: String,
    pub params: Vec<Value>,
    /// `$ref` of the JSON request body schema.
    pub body: Option<Value>,
    pub ok_status: u16,
    pub ok_description: String,
    /// `$ref` of the success body schema; `None` = no content.
    pub ok_schema: Option<Value>,
    pub ok_headers: Option<Value>,
    pub not_modified: bool,
    pub problems: Vec<u16>,
    pub security: Value,
}

/// Security requirements for an operation, derived from the *same* policy object that is enforced.
pub(crate) fn security(policy: &dyn Permission, resource: &str, op: Op) -> Value {
    let anon = policy.allows(&crate::permission::Access { principal: None, resource, operation: op });
    let mut req = Map::new();
    req.insert("sessionCookie".into(), json!([]));
    if !op.is_safe() {
        req.insert("csrfToken".into(), json!([]));
    }
    let mut list = vec![Value::Object(req)];
    if anon {
        list.insert(0, json!({}));
    }
    Value::Array(list)
}

pub(crate) fn problem_description(status: u16) -> &'static str {
    match status {
        400 => "Invalid request (malformed body or query parameter, unknown filter or ordering field).",
        401 => "Authentication required.",
        403 => "Permission denied (or CSRF check failed).",
        404 => "Not found.",
        406 => "None of the media types this operation produces is acceptable (`Accept` header).",
        409 => "Conflict with existing data.",
        412 => "The `If-Match` ETag no longer matches: the resource changed since it was read.",
        413 => "Request body too large.",
        415 => "Content-Type must be application/json.",
        422 => "Validation failed; `errors` lists messages per field.",
        428 => "An `If-Match` header is required for this write.",
        _ => StatusCode::from_u16(status).ok().and_then(|s| s.canonical_reason()).unwrap_or("Error"),
    }
}

pub(crate) fn problem_response(status: u16) -> Value {
    json!({
        "description": problem_description(status),
        "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } }
    })
}

impl OpDoc {
    pub(crate) fn build(self) -> Result<Operation, String> {
        self.build_with(|_| {})
    }

    /// `finish` changes the assembled JSON where the parts above do not say enough.
    pub(crate) fn build_with(self, finish: impl FnOnce(&mut Value)) -> Result<Operation, String> {
        let mut responses = Map::new();
        let mut ok = Map::new();
        ok.insert("description".into(), json!(self.ok_description));
        if let Some(schema) = &self.ok_schema {
            ok.insert("content".into(), json!({ "application/json": { "schema": schema } }));
        }
        if let Some(h) = self.ok_headers {
            ok.insert("headers".into(), h);
        }
        responses.insert(self.ok_status.to_string(), Value::Object(ok));
        if self.not_modified {
            responses.insert(
                "304".into(),
                json!({
                    "description": "The representation has not changed; the response has no body.",
                    "headers": etag_header(),
                }),
            );
        }
        for status in self.problems {
            responses.insert(status.to_string(), problem_response(status));
        }
        let mut op = json!({
            "tags": [self.tag],
            "operationId": self.id,
            "summary": self.summary,
            "description": self.description,
            "parameters": self.params,
            "responses": responses,
            "security": self.security,
        });
        if let Some(body) = self.body {
            op["requestBody"] =
                json!({ "required": true, "content": { "application/json": { "schema": body } } });
        }
        finish(&mut op);
        serde_json::from_value(op).map_err(|e| format!("operation '{}' is not valid OpenAPI: {e}", self.id))
    }
}

pub(crate) fn path_param(name: &str, schema: Value) -> Value {
    json!({ "name": name, "in": "path", "required": true, "schema": schema })
}

pub(crate) fn if_match_param(required: bool) -> Value {
    json!({
        "name": "If-Match", "in": "header", "required": required,
        "description": "The strong ETag of the object as last read (from an unexpanded GET, POST, PUT or PATCH). Expanded GET responses use a weak representation validator that is not valid for writes. The write is refused with 412 if the object changed since.",
        "schema": { "type": "string" }
    })
}

pub(crate) fn if_none_match_param() -> Value {
    json!({
        "name": "If-None-Match", "in": "header", "required": false,
        "description": "Return 304 without a body when this validator still matches the object.",
        "schema": { "type": "string" }
    })
}

pub(crate) fn etag_header() -> Value {
    json!({ "ETag": { "description": "Validator of this representation. Object responses use a strong ETag suitable for `If-Match`; an expanded GET uses a weak representation validator for `If-None-Match` only.", "schema": { "type": "string" } } })
}
