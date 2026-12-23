//! OpenAPI 3.0 description of the admin API, generated from model metadata.
//!
//! The admin API is the same for every model, so rather than hand-writing paths, each registered model
//! contributes its own concrete paths (`/models/posts/records`, ...) and schemas (`Post`, `PostInput`,
//! `PostPage`) derived from its [`ModelMeta`]. The document is built per request: a user only sees the
//! models and operations their permissions allow, exactly like `GET /models`.

use caravel_core::{FieldKind, FieldMeta, MAX_BULK_ITEMS, MAX_EXPORT_ROWS, MAX_PER_PAGE, ModelMeta};
use serde_json::{Map, Value, json};

use crate::permissions::{Action, Permissions};
use crate::session::COOKIE_NAME;

/// Make a model name safe to use as a schema / operationId component.
fn ident(s: &str) -> String {
    let cleaned: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    if cleaned.is_empty() { "Model".into() } else { cleaned }
}

fn field_schema(f: &FieldMeta) -> Value {
    let mut s = match f.kind {
        FieldKind::Integer => json!({ "type": "integer", "format": "int64" }),
        FieldKind::Boolean => json!({ "type": "boolean" }),
        FieldKind::String => json!({ "type": "string" }),
        FieldKind::Text => json!({ "type": "string" }),
        FieldKind::Date => json!({ "type": "string", "format": "date" }),
        FieldKind::Time => json!({ "type": "string", "format": "time" }),
        FieldKind::DateTime => json!({ "type": "string", "format": "date-time" }),
        FieldKind::Decimal => json!({ "type": "string", "format": "decimal" }),
        FieldKind::Enum => json!({
            "type": "string",
            "enum": f.choices.iter().map(|choice| choice.value).collect::<Vec<_>>(),
        }),
        FieldKind::Uuid => json!({ "type": "string", "format": "uuid" }),
        FieldKind::Json => json!({}),
        // `FieldKind` is `#[non_exhaustive]`: document an unknown kind permissively; server-side
        // validation stays the authority.
        _ => json!({}),
    };
    if let Some(max) = f.max_length {
        s["maxLength"] = json!(max);
    }
    if let Some(max_digits) = f.max_digits {
        s["x-max-digits"] = json!(max_digits);
    }
    if let Some(decimal_places) = f.decimal_places {
        s["x-decimal-places"] = json!(decimal_places);
    }
    if let Some(minimum) = f.min_value {
        s["x-caravel-min-value"] = json!(minimum);
        if matches!(f.kind, FieldKind::Integer) {
            s["minimum"] = json!(minimum.parse::<i64>().expect("derive validates integer bounds"));
        }
    }
    if let Some(maximum) = f.max_value {
        s["x-caravel-max-value"] = json!(maximum);
        if matches!(f.kind, FieldKind::Integer) {
            s["maximum"] = json!(maximum.parse::<i64>().expect("derive validates integer bounds"));
        }
    }
    if let Some(pattern) = f.pattern {
        // Rust regex syntax is not identical to OpenAPI's ECMA-262 dialect.
        s["x-caravel-rust-pattern"] = json!(pattern);
    }
    if matches!(f.kind, FieldKind::String | FieldKind::Text) && !f.blank && !f.nullable {
        s["minLength"] = json!(1);
        s["description"] = json!("Must not be blank.");
    }
    if f.nullable {
        s["nullable"] = json!(true);
    }
    if !f.editable {
        s["readOnly"] = json!(true);
    }
    s
}

fn record_schema(meta: &ModelMeta) -> Value {
    let props: Map<String, Value> =
        meta.fields.iter().map(|f| (f.name.to_owned(), field_schema(f))).collect();
    let required: Vec<&str> = meta.fields.iter().filter(|f| !f.nullable).map(|f| f.name).collect();
    json!({ "type": "object", "properties": props, "required": required })
}

/// Writable fields only. `all_required == false` is the PATCH body.
fn input_schema(meta: &ModelMeta, partial: bool) -> Value {
    let editable: Vec<&FieldMeta> = meta.fields.iter().filter(|f| f.editable).collect();
    let props: Map<String, Value> = editable
        .iter()
        .map(|f| {
            let mut s = field_schema(f);
            if let Some(o) = s.as_object_mut() {
                o.remove("readOnly");
            }
            (f.name.to_owned(), s)
        })
        .collect();
    let mut schema = json!({ "type": "object", "properties": props, "additionalProperties": false });
    if !partial {
        let required: Vec<&str> = editable.iter().filter(|f| f.required()).map(|f| f.name).collect();
        schema["required"] = json!(required);
    }
    schema
}

fn r(name: &str) -> Value {
    json!({ "$ref": format!("#/components/responses/{name}") })
}

fn param_ref(name: &str) -> Value {
    json!({ "$ref": format!("#/components/parameters/{name}") })
}

fn id_parameter(meta: &ModelMeta) -> Value {
    let schema = match meta.primary_key().kind {
        FieldKind::Integer => json!({ "type": "integer", "format": "int64" }),
        FieldKind::Uuid => json!({ "type": "string", "format": "uuid" }),
        _ => json!({ "type": "string" }),
    };
    json!({ "name": "id", "in": "path", "required": true, "schema": schema })
}

fn security() -> Value {
    json!([{ "cookieAuth": [] }])
}

fn filter_parameter(f: &FieldMeta) -> Value {
    json!({
        "name": format!("filter.{}", f.name),
        "in": "query",
        "required": false,
        "description": format!("Exact filter on `{}`. Repeat the parameter to match any supplied value.", f.name),
        "style": "form",
        "explode": true,
        "schema": { "type": "array", "items": field_schema_plain(f) },
    })
}

fn range_filter_parameter(f: &FieldMeta, suffix: &str, description: &str) -> Value {
    json!({
        "name": format!("filter.{}__{}", f.name, suffix),
        "in": "query",
        "required": false,
        "description": format!("{description} bound for `{}`.", f.name),
        "schema": field_schema_plain(f),
    })
}

fn field_schema_plain(f: &FieldMeta) -> Value {
    let mut s = field_schema(f);
    if let Some(o) = s.as_object_mut() {
        for k in ["readOnly", "nullable", "minLength", "maxLength", "description"] {
            o.remove(k);
        }
    }
    s
}

/// The shape of one nested child object in a create body: the child model's
/// writable fields, minus the foreign key pointing at the parent — the server
/// injects the parent's primary key there, so a client must not supply it.
fn nested_items_schema(child: &ModelMeta, parent_slug: &str) -> Value {
    let editable: Vec<&FieldMeta> = child
        .fields
        .iter()
        .filter(|f| f.editable && !f.foreign_key.as_ref().is_some_and(|fk| fk.model == parent_slug))
        .collect();
    let props: Map<String, Value> = editable
        .iter()
        .map(|f| {
            let mut s = field_schema(f);
            if let Some(o) = s.as_object_mut() {
                o.remove("readOnly");
            }
            (f.name.to_owned(), s)
        })
        .collect();
    let required: Vec<&str> = editable.iter().filter(|f| f.required()).map(|f| f.name).collect();
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}

/// Documents the nested child arrays a create body may carry: one array
/// property per `#[admin(nested = "...")]` declaration the caller may add to.
/// Only the create body accepts them; an update rejects the key as unknown.
fn add_nested_properties(input: &mut Value, meta: &ModelMeta, models: &[&ModelMeta], perms: &Permissions) {
    for &child_slug in meta.nested {
        if !perms.allows(child_slug, Action::Add) {
            continue;
        }
        let Some(child) = models.iter().find(|m| m.slug == child_slug).copied() else {
            continue;
        };
        let Some(props) = input.get_mut("properties").and_then(|p| p.as_object_mut()) else {
            continue;
        };
        props.insert(
            child_slug.to_owned(),
            json!({
                "type": "array",
                "maxItems": MAX_BULK_ITEMS,
                "items": nested_items_schema(child, meta.slug),
                "description": format!(
                    "Nested {} created together with this {} in one transaction; the link to the parent is set \
                     server-side. Create bodies only: updates reject the key as unknown.",
                    child.verbose_name_plural, meta.verbose_name,
                ),
            }),
        );
    }
}

fn model_paths(
    meta: &ModelMeta,
    models: &[&ModelMeta],
    perms: &Permissions,
    paths: &mut Map<String, Value>,
    schemas: &mut Map<String, Value>,
) {
    let slug = meta.slug;
    let name = ident(meta.name);
    let tag = meta.verbose_name_plural;
    let can = |a: Action| perms.allows(slug, a);
    if !Action::ALL.into_iter().any(can) {
        return;
    }

    schemas.insert(name.clone(), record_schema(meta));
    let mut input = input_schema(meta, false);
    add_nested_properties(&mut input, meta, models, perms);
    schemas.insert(format!("{name}Input"), input);
    schemas.insert(format!("{name}Patch"), input_schema(meta, true));
    schemas.insert(
        format!("{name}Page"),
        json!({
            "type": "object",
            "required": ["results", "total", "page", "per_page"],
            "properties": {
                "results": { "type": "array", "items": { "$ref": format!("#/components/schemas/{name}") } },
                "total": { "type": "integer", "format": "int64" },
                "page": { "type": "integer", "format": "int64" },
                "per_page": { "type": "integer", "format": "int64" },
            },
        }),
    );

    if can(Action::Change) || can(Action::Delete) {
        schemas.insert(
            format!("{name}BulkTarget"),
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["id", "etag"],
                "properties": {
                    "id": field_schema_plain(meta.primary_key()),
                    "etag": {
                        "type": "string",
                        "description": "Quoted strong ETag returned by the current record response.",
                        "pattern": "^\\\"[0-9a-fA-F]{32}\\\"$",
                    },
                },
            }),
        );
    }
    if can(Action::Change) {
        schemas.insert(
            format!("{name}BulkUpdate"),
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["items", "changes"],
                "properties": {
                    "items": {
                        "type": "array", "minItems": 1, "maxItems": MAX_BULK_ITEMS,
                        "items": { "$ref": format!("#/components/schemas/{name}BulkTarget") },
                    },
                    "changes": { "$ref": format!("#/components/schemas/{name}Patch") },
                },
            }),
        );
        schemas.insert(
            format!("{name}BulkUpdateResult"),
            json!({
                "type": "object",
                "required": ["updated", "results"],
                "properties": {
                    "updated": { "type": "integer", "minimum": 0, "maximum": MAX_BULK_ITEMS },
                    "results": { "type": "array", "items": { "$ref": format!("#/components/schemas/{name}") } },
                },
            }),
        );
    }
    if can(Action::Delete) {
        schemas.insert(
            format!("{name}BulkDelete"),
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["items"],
                "properties": {
                    "items": {
                        "type": "array", "minItems": 1, "maxItems": MAX_BULK_ITEMS,
                        "items": { "$ref": format!("#/components/schemas/{name}BulkTarget") },
                    },
                },
            }),
        );
        schemas.insert(
            format!("{name}BulkDeleteResult"),
            json!({
                "type": "object",
                "required": ["deleted"],
                "properties": { "deleted": { "type": "integer", "minimum": 1, "maximum": MAX_BULK_ITEMS } },
            }),
        );
    }

    let record_ref = json!({ "$ref": format!("#/components/schemas/{name}") });
    let json_body = |schema: &str| json!({ "required": true, "content": { "application/json": { "schema": { "$ref": format!("#/components/schemas/{schema}") } } } });
    let record_response = |desc: &str| {
        json!({
            "description": desc,
            "headers": { "ETag": { "$ref": "#/components/headers/ETag" } },
            "content": { "application/json": { "schema": record_ref.clone() } },
        })
    };

    if can(Action::View) {
        paths.insert(
            format!("/models/{slug}"),
            json!({ "get": {
                "tags": [tag], "operationId": format!("{slug}_describe"), "summary": format!("Describe {}", meta.verbose_name),
                "description": "Field metadata used by the admin UI: kinds, limits, which fields are editable, sortable, filterable.",
                "security": security(),
                "responses": { "200": { "description": "Model metadata", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ModelMeta" } } } },
                               "401": r("Unauthorized"), "404": r("NotFound") },
            } }),
        );
        paths.insert(format!("/models/{slug}/choices"), json!({ "get": {
            "tags": [tag], "operationId": format!("{slug}_choices"), "summary": format!("Find {} by id", meta.verbose_name_plural),
            "security": security(), "parameters": [{ "name": "ids", "in": "query", "required": true,
                "description": "One to 100 comma-separated record ids.", "schema": { "type": "string" } }],
            "responses": { "200": { "description": "Matching records", "content": { "application/json": { "schema": {
                "type": "array", "items": { "$ref": format!("#/components/schemas/{name}") }
            } } } }, "400": r("BadRequest"), "401": r("Unauthorized"), "404": r("NotFound") },
        } }));
    }

    let mut collection = Map::new();
    if can(Action::View) {
        let sortable: Vec<String> = meta
            .fields
            .iter()
            .filter(|f| f.sortable)
            .flat_map(|f| [f.name.to_owned(), format!("-{}", f.name)])
            .collect();
        // Shared by listing and export: sort, search and filter allowlists.
        let mut common = Vec::new();
        if !sortable.is_empty() {
            common.push(json!({ "name": "sort", "in": "query", "required": false,
                "description": "Field to sort by; prefix with `-` for descending. Default: newest first.",
                "schema": { "type": "string", "enum": sortable } }));
        }
        let searchable: Vec<&str> = meta.fields.iter().filter(|f| f.searchable).map(|f| f.name).collect();
        if !searchable.is_empty() {
            let mode =
                if meta.full_text.is_some() { "Full-text phrase" } else { "Case-insensitive substring" };
            common.push(json!({ "name": "q", "in": "query", "required": false,
                "description": format!("{mode} search over: {}.", searchable.join(", ")),
                "schema": { "type": "string" } }));
        }
        for field in meta.fields.iter().filter(|f| f.filterable) {
            common.push(filter_parameter(field));
            if caravel_core::supports_range(field.kind) {
                common.push(range_filter_parameter(field, "gte", "Inclusive lower"));
                common.push(range_filter_parameter(field, "lte", "Inclusive upper"));
            }
        }
        let mut list_params = vec![param_ref("Page"), param_ref("PerPage")];
        list_params.extend(common.iter().cloned());
        collection.insert(
            "get".into(),
            json!({
                "tags": [tag], "operationId": format!("{slug}_list"), "summary": format!("List {}", meta.verbose_name_plural),
                "security": security(), "parameters": list_params,
                "responses": { "200": { "description": "A page of records", "content": { "application/json": { "schema": { "$ref": format!("#/components/schemas/{name}Page") } } } },
                               "400": r("BadRequest"), "401": r("Unauthorized"), "404": r("NotFound") },
            }),
        );

        let mut export_params = vec![param_ref("ExportFormat")];
        export_params.extend(common);
        paths.insert(format!("/models/{slug}/export"), json!({ "get": {
            "tags": [tag], "operationId": format!("{slug}_export"), "summary": format!("Export {}", meta.verbose_name_plural),
            "description": format!(
                "Streams every matching record as a file, at most {MAX_EXPORT_ROWS} records; \
                 `X-Caravel-Truncated` says whether the query matched more. Paging does not apply; \
                 filters, sort and search use the same allowlists as listing."),
            "security": security(), "parameters": export_params,
            "responses": { "200": {
                "description": "The export file",
                "headers": { "X-Caravel-Truncated": { "$ref": "#/components/headers/Truncated" } },
                "content": {
                    "text/csv": { "schema": { "type": "string", "description": "RFC 4180; header row of field names." } },
                    "application/json": { "schema": { "type": "array", "items": { "$ref": format!("#/components/schemas/{name}") } } }
                }
            }, "400": r("BadRequest"), "401": r("Unauthorized"), "404": r("NotFound") },
        } }));
    }
    if can(Action::Add) {
        collection.insert(
            "post".into(),
            json!({
                "tags": [tag], "operationId": format!("{slug}_create"), "summary": format!("Create a {}", meta.verbose_name),
                "security": security(), "parameters": [param_ref("CsrfToken")], "requestBody": json_body(&format!("{name}Input")),
                "responses": { "201": record_response("Created"), "400": r("BadRequest"), "401": r("Unauthorized"),
                               "403": r("Forbidden"), "404": r("NotFound"), "415": r("UnsupportedMediaType"), "422": r("ValidationFailed") },
            }),
        );
    }
    if !collection.is_empty() {
        paths.insert(format!("/models/{slug}/records"), Value::Object(collection));
    }

    let mut item = Map::new();
    if can(Action::View) {
        item.insert(
            "get".into(),
            json!({
                "tags": [tag], "operationId": format!("{slug}_get"), "summary": format!("Retrieve a {}", meta.verbose_name),
                "description": "The `ETag` response header is the version you must send back as `If-Match` when updating or deleting.",
                "security": security(), "parameters": [id_parameter(meta), param_ref("IfNoneMatch")],
                "responses": { "200": record_response("The record"),
                    "304": { "description": "Not modified", "headers": { "ETag": { "$ref": "#/components/headers/ETag" } } },
                    "401": r("Unauthorized"), "404": r("NotFound") },
            }),
        );
    }
    if can(Action::Change) {
        for (method, partial, summary) in [("put", false, "Replace"), ("patch", true, "Update")] {
            item.insert(
                method.into(),
                json!({
                    "tags": [tag], "operationId": format!("{slug}_{}", if partial { "patch" } else { "replace" }),
                    "summary": format!("{summary} a {}", meta.verbose_name),
                    "description": if partial { "Only the supplied fields change." } else { "Every required field must be supplied." },
                    "security": security(),
                    "parameters": [id_parameter(meta), param_ref("CsrfToken"), param_ref("IfMatch")],
                    "requestBody": json_body(&format!("{name}{}", if partial { "Patch" } else { "Input" })),
                    "responses": { "200": record_response("The updated record"), "400": r("BadRequest"), "401": r("Unauthorized"),
                                   "403": r("Forbidden"), "404": r("NotFound"), "412": r("PreconditionFailed"),
                                   "415": r("UnsupportedMediaType"), "422": r("ValidationFailed"), "428": r("PreconditionRequired") },
                }),
            );
        }
    }
    if can(Action::Delete) {
        item.insert(
            "delete".into(),
            json!({
                "tags": [tag], "operationId": format!("{slug}_delete"), "summary": format!("Delete a {}", meta.verbose_name),
                "security": security(),
                "parameters": [id_parameter(meta), param_ref("CsrfToken"), param_ref("IfMatch")],
                "responses": { "204": { "description": "Deleted" }, "400": r("BadRequest"), "401": r("Unauthorized"),
                               "403": r("Forbidden"), "404": r("NotFound"), "412": r("PreconditionFailed"),
                               "422": r("ValidationFailed"), "428": r("PreconditionRequired") },
            }),
        );
    }
    if !item.is_empty() {
        paths.insert(format!("/models/{slug}/records/{{id}}"), Value::Object(item));
    }

    let mut bulk = Map::new();
    if can(Action::Change) {
        bulk.insert(
            "patch".into(),
            json!({
                "tags": [tag], "operationId": format!("{slug}_bulk_update"),
                "summary": format!("Update multiple {}", meta.verbose_name_plural),
                "description": format!("Atomically applies one partial update to 1–{MAX_BULK_ITEMS} records. Every item supplies its current ETag; any failure rolls back the entire request."),
                "security": security(), "parameters": [param_ref("CsrfToken")],
                "requestBody": json_body(&format!("{name}BulkUpdate")),
                "responses": { "200": { "description": "Updated records", "content": { "application/json": { "schema": { "$ref": format!("#/components/schemas/{name}BulkUpdateResult") } } } },
                    "400": r("BadRequest"), "401": r("Unauthorized"), "403": r("Forbidden"), "404": r("NotFound"),
                    "412": r("PreconditionFailed"), "415": r("UnsupportedMediaType"), "422": r("ValidationFailed") },
            }),
        );
    }
    if can(Action::Delete) {
        bulk.insert(
            "delete".into(),
            json!({
                "tags": [tag], "operationId": format!("{slug}_bulk_delete"),
                "summary": format!("Delete multiple {}", meta.verbose_name_plural),
                "description": format!("Atomically deletes 1–{MAX_BULK_ITEMS} records. Every item supplies its current ETag; any failure rolls back the entire request."),
                "security": security(), "parameters": [param_ref("CsrfToken")],
                "requestBody": json_body(&format!("{name}BulkDelete")),
                "responses": { "200": { "description": "Deleted count", "content": { "application/json": { "schema": { "$ref": format!("#/components/schemas/{name}BulkDeleteResult") } } } },
                    "400": r("BadRequest"), "401": r("Unauthorized"), "403": r("Forbidden"), "404": r("NotFound"),
                    "412": r("PreconditionFailed"), "415": r("UnsupportedMediaType") },
            }),
        );
    }
    if !bulk.is_empty() {
        paths.insert(format!("/models/{slug}/records/bulk"), Value::Object(bulk));
    }
}

/// Build the document for one caller. `is_superuser` additionally documents the audit log.
pub fn document(models: &[&ModelMeta], perms: &Permissions, version: &str) -> Value {
    let mut paths = Map::new();
    let mut schemas = Map::new();

    paths.insert(
        "/login".into(),
        json!({ "post": {
            "tags": ["Authentication"], "operationId": "login", "summary": "Sign in",
            "description": "Sets the `caravel_admin_session` cookie and returns the CSRF token to send as `X-CSRF-Token` on every later state-changing request. Rate limited.",
            "requestBody": { "required": true, "content": { "application/json": { "schema": {
                "type": "object", "required": ["username", "password"],
                "properties": { "username": { "type": "string" }, "password": { "type": "string", "format": "password" } } } } } },
            "responses": { "200": { "description": "Signed in", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Session" } } } },
                           "401": { "description": "Invalid username or password (one generic answer for every cause)", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Error" } } } },
                           "403": r("Forbidden"), "415": r("UnsupportedMediaType"), "429": { "description": "Too many attempts; see `Retry-After`", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Error" } } } } },
        } }),
    );
    paths.insert(
        "/logout".into(),
        json!({ "post": { "tags": ["Authentication"], "operationId": "logout", "summary": "Sign out",
            "security": security(), "parameters": [param_ref("CsrfToken")],
            "responses": { "204": { "description": "Signed out; the session is destroyed server-side" }, "401": r("Unauthorized"), "403": r("Forbidden") } } }),
    );
    paths.insert(
        "/session".into(),
        json!({ "get": { "tags": ["Authentication"], "operationId": "session", "summary": "Current session",
            "description": "Who you are, your CSRF token, and what you may do on each model.",
            "security": security(),
            "responses": { "200": { "description": "The session", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Session" } } } }, "401": r("Unauthorized") } } }),
    );
    paths.insert("/account".into(), json!({ "get": {
        "tags": ["Authentication"], "operationId": "account", "summary": "Current account and its ETag",
        "security": security(), "responses": { "200": { "description": "Account", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Account"}}}}, "401": r("Unauthorized") }
    }}));
    paths.insert("/account/password".into(), json!({ "put": {
        "tags": ["Authentication"], "operationId": "change_password", "summary": "Change your password",
        "security": security(), "parameters": [param_ref("CsrfToken"),param_ref("IfMatch")],
        "requestBody": {"required":true,"content":{"application/json":{"schema":{"type":"object","required":["current_password","new_password"],"properties":{"current_password":{"type":"string","format":"password"},"new_password":{"type":"string","format":"password"}}}}}},
        "responses": {"204":{"description":"Password changed; other sessions revoked"},"400":r("BadRequest"),"401":r("Unauthorized"),"403":r("Forbidden"),"412":r("PreconditionFailed"),"428":r("PreconditionRequired")}
    }}));
    paths.insert(
        "/models".into(),
        json!({ "get": { "tags": ["Authentication"], "operationId": "models_list", "summary": "Discover models",
            "description": "Only models you may view.", "security": security(),
            "responses": { "200": { "description": "Models and your permissions", "content": { "application/json": { "schema": {
                "type": "object", "properties": { "models": { "type": "array", "items": { "$ref": "#/components/schemas/ModelMeta" } } } } } } },
                           "401": r("Unauthorized") } } }),
    );
    paths.insert("/sessions".into(), json!({
        "get": {"tags":["Sessions"],"operationId":"sessions_list","summary":"List your own sessions","security":security(),
            "responses":{"200":{"description":"Your sessions, oldest first; `current` marks the one this request authenticated with","content":{"application/json":{"schema":{"type":"object","properties":{"results":{"type":"array","items":{"$ref":"#/components/schemas/UserSession"}}}}}}},"401":r("Unauthorized"),"403":r("Forbidden")}}
    }));
    paths.insert("/sessions/{id}".into(), json!({
        "get":{"tags":["Sessions"],"operationId":"sessions_get","summary":"Get one of your sessions and its ETag","security":security(),"parameters":[param_ref("Id")],
            "responses":{"200":{"description":"Session","content":{"application/json":{"schema":{"$ref":"#/components/schemas/UserSession"}}}},"401":r("Unauthorized"),"403":r("Forbidden"),"404":r("NotFound")}},
        "delete":{"tags":["Sessions"],"operationId":"sessions_revoke","summary":"Revoke one of your sessions; its next request is a 401","security":security(),"parameters":[param_ref("Id"),param_ref("CsrfToken"),param_ref("IfMatch")],
            "responses":{"204":{"description":"Revoked"},"401":r("Unauthorized"),"403":r("Forbidden"),"404":r("NotFound"),"412":r("PreconditionFailed"),"428":r("PreconditionRequired")}}
    }));

    for meta in models {
        model_paths(meta, models, perms, &mut paths, &mut schemas);
    }

    if perms.is_superuser() {
        paths.insert("/users".into(), json!({
            "get": {"tags":["Accounts"],"operationId":"users_list","summary":"List accounts","security":security(),
                "responses":{"200":{"description":"Accounts","content":{"application/json":{"schema":{"type":"object","properties":{"results":{"type":"array","items":{"$ref":"#/components/schemas/Account"}}}}}}},"401":r("Unauthorized"),"403":r("Forbidden")}},
            "post": {"tags":["Accounts"],"operationId":"users_create","summary":"Create a restricted account","security":security(),"parameters":[param_ref("CsrfToken")],
                "requestBody":{"required":true,"content":{"application/json":{"schema":{"type":"object","required":["username","password"],"properties":{"username":{"type":"string"},"password":{"type":"string","format":"password"}}}}}},
                "responses":{"201":{"description":"Created account","content":{"application/json":{"schema":{"$ref":"#/components/schemas/Account"}}}},"400":r("BadRequest"),"401":r("Unauthorized"),"403":r("Forbidden")}}
        }));
        paths.insert("/users/{id}".into(), json!({
            "get":{"tags":["Accounts"],"operationId":"users_get","summary":"Get account and ETag","security":security(),"parameters":[param_ref("Id")],
                "responses":{"200":{"description":"Account","content":{"application/json":{"schema":{"$ref":"#/components/schemas/Account"}}}},"401":r("Unauthorized"),"403":r("Forbidden"),"404":r("NotFound")}},
            "put":{"tags":["Accounts"],"operationId":"users_update","summary":"Set active status and model grants","security":security(),"parameters":[param_ref("Id"),param_ref("CsrfToken"),param_ref("IfMatch")],
                "requestBody":{"required":true,"content":{"application/json":{"schema":{"type":"object","required":["is_active","grants"],"properties":{"is_active":{"type":"boolean"},"grants":{"type":"array","items":{"$ref":"#/components/schemas/Grant"}}}}}}},
                "responses":{"200":{"description":"Updated account","content":{"application/json":{"schema":{"$ref":"#/components/schemas/Account"}}}},"400":r("BadRequest"),"401":r("Unauthorized"),"403":r("Forbidden"),"404":r("NotFound"),"412":r("PreconditionFailed"),"428":r("PreconditionRequired")}}
        }));
        paths.insert("/users/{id}/password".into(),json!({"put":{"tags":["Accounts"],"operationId":"users_reset_password","summary":"Reset account password","security":security(),"parameters":[param_ref("Id"),param_ref("CsrfToken"),param_ref("IfMatch")],
            "requestBody":{"required":true,"content":{"application/json":{"schema":{"type":"object","required":["new_password"],"properties":{"new_password":{"type":"string","format":"password"}}}}}},
            "responses":{"204":{"description":"Password reset; target sessions revoked"},"400":r("BadRequest"),"401":r("Unauthorized"),"403":r("Forbidden"),"404":r("NotFound"),"412":r("PreconditionFailed"),"428":r("PreconditionRequired")}}}));
        paths.insert("/groups".into(), json!({
            "get": {"tags":["Groups"],"operationId":"groups_list","summary":"List groups with grants and members","security":security(),
                "responses":{"200":{"description":"Groups","content":{"application/json":{"schema":{"type":"object","properties":{"results":{"type":"array","items":{"$ref":"#/components/schemas/Group"}}}}}}},"401":r("Unauthorized"),"403":r("Forbidden")}},
            "post": {"tags":["Groups"],"operationId":"groups_create","summary":"Create an empty group","security":security(),"parameters":[param_ref("CsrfToken")],
                "requestBody":{"required":true,"content":{"application/json":{"schema":{"type":"object","required":["name"],"properties":{"name":{"type":"string","pattern":"^[a-z0-9_-]{1,100}$"}}}}}},
                "responses":{"201":{"description":"Created group","content":{"application/json":{"schema":{"$ref":"#/components/schemas/Group"}}}},"400":r("BadRequest"),"401":r("Unauthorized"),"403":r("Forbidden")}}
        }));
        paths.insert("/groups/{id}".into(), json!({
            "get":{"tags":["Groups"],"operationId":"groups_get","summary":"Get group and ETag","security":security(),"parameters":[param_ref("Id")],
                "responses":{"200":{"description":"Group","content":{"application/json":{"schema":{"$ref":"#/components/schemas/Group"}}}},"401":r("Unauthorized"),"403":r("Forbidden"),"404":r("NotFound")}},
            "put":{"tags":["Groups"],"operationId":"groups_update","summary":"Replace the group's grants and members","security":security(),"parameters":[param_ref("Id"),param_ref("CsrfToken"),param_ref("IfMatch")],
                "requestBody":{"required":true,"content":{"application/json":{"schema":{"type":"object","required":["grants","members"],"properties":{"grants":{"type":"array","items":{"$ref":"#/components/schemas/Grant"}},"members":{"type":"array","items":{"type":"integer"},"description":"Account ids"}}}}}},
                "responses":{"200":{"description":"Updated group","content":{"application/json":{"schema":{"$ref":"#/components/schemas/Group"}}}},"400":r("BadRequest"),"401":r("Unauthorized"),"403":r("Forbidden"),"404":r("NotFound"),"412":r("PreconditionFailed"),"428":r("PreconditionRequired")}},
            "delete":{"tags":["Groups"],"operationId":"groups_delete","summary":"Delete the group, its grants and memberships","security":security(),"parameters":[param_ref("Id"),param_ref("CsrfToken"),param_ref("IfMatch")],
                "responses":{"204":{"description":"Deleted"},"401":r("Unauthorized"),"403":r("Forbidden"),"404":r("NotFound"),"412":r("PreconditionFailed"),"428":r("PreconditionRequired")}}
        }));
        paths.insert("/tokens".into(), json!({
            "get": {"tags":["Tokens"],"operationId":"tokens_list","summary":"List bearer tokens (never the secrets)","security":security(),
                "responses":{"200":{"description":"Tokens","content":{"application/json":{"schema":{"type":"object","properties":{"results":{"type":"array","items":{"$ref":"#/components/schemas/Token"}}}}}}},"401":r("Unauthorized"),"403":r("Forbidden")}},
            "post": {"tags":["Tokens"],"operationId":"tokens_create","summary":"Issue a bearer token for a user; the secret is shown exactly once","security":security(),"parameters":[param_ref("CsrfToken")],
                "requestBody":{"required":true,"content":{"application/json":{"schema":{"type":"object","required":["username","name","ttl_seconds"],"properties":{"username":{"type":"string"},"name":{"type":"string","maxLength":100},"ttl_seconds":{"type":"integer","minimum":1,"maximum":315360000,"description":"Lifetime in seconds; the CLI default of 90 days is M4-05"}}}}}},
                "responses":{"201":{"description":"Created token; the plaintext `token` field is the only copy of the secret","content":{"application/json":{"schema":{"allOf":[{"$ref":"#/components/schemas/Token"},{"type":"object","properties":{"token":{"type":"string"}}}]}}}},"400":r("BadRequest"),"401":r("Unauthorized"),"403":r("Forbidden")}}
        }));
        paths.insert("/tokens/{id}".into(), json!({
            "get":{"tags":["Tokens"],"operationId":"tokens_get","summary":"Get a token's lifecycle (never its secret)","security":security(),"parameters":[param_ref("Id")],
                "responses":{"200":{"description":"Token","content":{"application/json":{"schema":{"$ref":"#/components/schemas/Token"}}}},"401":r("Unauthorized"),"403":r("Forbidden"),"404":r("NotFound")}},
            "delete":{"tags":["Tokens"],"operationId":"tokens_revoke","summary":"Revoke a token; effective on its next request","security":security(),"parameters":[param_ref("Id"),param_ref("CsrfToken"),param_ref("IfMatch")],
                "responses":{"204":{"description":"Revoked"},"401":r("Unauthorized"),"403":r("Forbidden"),"404":r("NotFound"),"412":r("PreconditionFailed"),"428":r("PreconditionRequired")}}
        }));
        paths.insert(
            "/audit".into(),
            json!({ "get": { "tags": ["Audit"], "operationId": "audit_list", "summary": "Audit log (superusers)",
                "security": security(),
                "parameters": [param_ref("Page"), param_ref("PerPage")],
                "responses": { "200": { "description": "Newest first", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/AuditPage" } } } },
                               "400": r("BadRequest"), "401": r("Unauthorized"), "403": r("Forbidden") } } }),
        );
    }

    let error = json!({ "$ref": "#/components/schemas/Error" });
    let err_resp = |desc: &str, schema: Value| json!({ "description": desc, "content": { "application/json": { "schema": schema } } });
    let mut all_schemas = Map::new();
    all_schemas.extend(schemas);
    all_schemas.insert("Error".into(), json!({
        "type": "object", "required": ["error"],
        "properties": { "error": { "type": "object", "required": ["code", "message"], "properties": {
            "code": { "type": "string", "example": "validation_error" }, "message": { "type": "string" },
            "fields": { "type": "object", "description": "Per-field messages; `__all__` holds problems not tied to one field.",
                        "additionalProperties": { "type": "array", "items": { "type": "string" } } } } } },
    }));
    all_schemas.insert("Session".into(), json!({
        "type": "object", "properties": {
            "user": { "type": "object", "properties": { "username": { "type": "string" } } },
            "csrf_token": { "type": "string", "description": "Send as `X-CSRF-Token` on every non-GET request." },
            "permissions": { "type": "object", "properties": { "is_superuser": { "type": "boolean" },
                "models": { "type": "object", "additionalProperties": { "type": "array", "items": { "type": "string", "enum": ["view", "add", "change", "delete"] } } } } } } }));
    all_schemas.insert("Grant".into(),json!({"type":"object","required":["model","action"],"properties":{"model":{"type":"string"},"action":{"type":"string","enum":["view","add","change","delete"]}}}));
    all_schemas.insert("Group".into(),json!({"type":"object","properties":{"id":{"type":"integer"},"name":{"type":"string"},"created_at":{"type":"integer"},"grants":{"type":"array","items":{"$ref":"#/components/schemas/Grant"}},"members":{"type":"array","items":{"type":"object","properties":{"id":{"type":"integer"},"username":{"type":"string"}}}}}}));
    all_schemas.insert("Token".into(),json!({"type":"object","properties":{"id":{"type":"integer"},"user_id":{"type":"integer"},"name":{"type":"string"},"prefix":{"type":"string","description":"First 8 characters of the secret: a lookup hint, not a credential"},"created_at":{"type":"integer"},"expires_at":{"type":"integer"},"last_used_at":{"type":"integer","nullable":true},"revoked_at":{"type":"integer","nullable":true}}}));
    all_schemas.insert("UserSession".into(),json!({"type":"object","properties":{"id":{"type":"integer"},"created_at":{"type":"integer"},"last_seen_at":{"type":"integer"},"expires_at":{"type":"integer"},"current":{"type":"boolean","description":"True for the session the calling request authenticated with"}}}));
    all_schemas.insert("Account".into(),json!({"type":"object","properties":{"id":{"type":"integer"},"username":{"type":"string"},"is_active":{"type":"boolean"},"is_superuser":{"type":"boolean"},"created_at":{"type":"integer"},"grants":{"type":"array","items":{"$ref":"#/components/schemas/Grant"}}}}));
    let mut model_meta_schema = json!({
        "type": "object", "properties": {
            "name": { "type": "string" }, "slug": { "type": "string" }, "verbose_name": { "type": "string" }, "verbose_name_plural": { "type": "string" },
            "unique_together": { "type": "array", "items": { "type": "array", "items": { "type": "string" } } },
            "fields": { "type": "array", "items": { "type": "object", "properties": {
                "name": { "type": "string" }, "label": { "type": "string" }, "kind": { "type": "string", "enum": ["integer", "string", "text", "boolean", "date", "time", "datetime", "decimal", "enum", "uuid", "json"] },
                "max_length": { "type": "integer", "nullable": true }, "max_digits": { "type": "integer", "nullable": true },
                "decimal_places": { "type": "integer", "nullable": true },
                "min_value": { "type": "string", "nullable": true }, "max_value": { "type": "string", "nullable": true },
                "pattern": { "type": "string", "nullable": true },
                "choices": { "type": "array", "items": { "type": "object", "properties": { "value": { "type": "string" }, "label": { "type": "string" } } } },
                "nullable": { "type": "boolean" }, "primary_key": { "type": "boolean" },
                "auto": { "type": "boolean" }, "editable": { "type": "boolean" }, "blank": { "type": "boolean" },
                "sortable": { "type": "boolean" }, "filterable": { "type": "boolean" }, "searchable": { "type": "boolean" },
                "unique": { "type": "boolean" }, "foreign_key": { "type": "object", "nullable": true, "properties": {
                    "model": { "type": "string" }, "table": { "type": "string" }, "column": { "type": "string" }
                } } } } } } });
    model_meta_schema["properties"]["full_text"] = json!({ "type": "string", "nullable": true });
    model_meta_schema["properties"]["nested"] = json!({
        "type": "array", "items": { "type": "string" },
        "description": "Child-model slugs whose records may be created alongside a parent in one create body \
                        (`#[admin(nested = \"...\")]`): explicit, never implicit." });
    all_schemas.insert("ModelMeta".into(), model_meta_schema);
    all_schemas.insert("AuditPage".into(), json!({
        "type": "object", "properties": {
            "results": { "type": "array", "items": { "type": "object", "properties": {
                "id": { "type": "integer" }, "at": { "type": "integer", "description": "Unix seconds (UTC)" }, "username": { "type": "string" },
                "event": { "type": "string" }, "model": { "type": "string", "nullable": true }, "record_id": { "type": "integer", "nullable": true },
                "detail": { "type": "object", "nullable": true, "additionalProperties": true } } } },
            "total": { "type": "integer" }, "page": { "type": "integer" }, "per_page": { "type": "integer" } } }));

    json!({
        "openapi": "3.0.3",
        "info": {
            "title": "Caravel admin API",
            "version": version,
            "description": "JSON API behind the Caravel admin. **Authentication is a session cookie**: sign in at `/admin/` (or `POST /login`) in the same browser, \
    then use *Try it out* here — the browser sends the cookie. Every state-changing request also needs the `X-CSRF-Token` shown by `GET /session`, \
    and updates and deletes need `If-Match` with the record's current `ETag`. This document lists only what *your* account may do.",
        },
        "servers": [{ "url": "/admin/api" }],
        "paths": paths,
        "components": {
            "securitySchemes": { "cookieAuth": { "type": "apiKey", "in": "cookie", "name": COOKIE_NAME,
                "description": "HttpOnly session cookie set by login. Swagger UI cannot set it; sign in at /admin/ first." } },
            "schemas": all_schemas,
            "headers": {
                "ETag": { "description": "Strong validator of the record's current state; send it back as `If-Match`.", "schema": { "type": "string", "example": "\"69d5a6f5f00dd88730ed6d6350bcff08\"" } },
                "Truncated": { "description": "`1` when the export query matched more records than the cap allowed.", "schema": { "type": "string", "enum": ["0", "1"] } },
            },
            "parameters": {
                "Id": { "name": "id", "in": "path", "required": true, "schema": { "type": "integer", "format": "int64" } },
                "Page": { "name": "page", "in": "query", "required": false, "schema": { "type": "integer", "minimum": 1, "default": 1 } },
                "PerPage": { "name": "per_page", "in": "query", "required": false, "schema": { "type": "integer", "minimum": 1, "maximum": MAX_PER_PAGE, "default": 25 } },
                "ExportFormat": { "name": "format", "in": "query", "required": false, "description": "Output format of the export.", "schema": { "type": "string", "enum": ["csv", "json"], "default": "csv" } },
                "CsrfToken": { "name": "X-CSRF-Token", "in": "header", "required": true, "description": "From `GET /session` or the login response.", "schema": { "type": "string" } },
                "IfMatch": { "name": "If-Match", "in": "header", "required": true, "description": "The quoted `ETag` of the version you are changing, e.g. `\"69d5…\"`.", "schema": { "type": "string" } },
                "IfNoneMatch": { "name": "If-None-Match", "in": "header", "required": false, "description": "Return 304 without a body when this validator still matches.", "schema": { "type": "string" } },
            },
            "responses": {
                "BadRequest": err_resp("Malformed request, unknown parameter, or a field outside the sort/filter allowlist", error.clone()),
                "Unauthorized": err_resp("No valid session", error.clone()),
                "Forbidden": err_resp("CSRF or Origin check failed, or you lack permission on a model you can view", error.clone()),
                "NotFound": err_resp("Unknown record, or a model you cannot see", error.clone()),
                "UnsupportedMediaType": err_resp("Send `Content-Type: application/json`", error.clone()),
                "PreconditionFailed": err_resp("The record changed since you read it; nothing was written. Re-read and retry.", error.clone()),
                "PreconditionRequired": err_resp("Updates and deletes require `If-Match`", error.clone()),
                "ValidationFailed": err_resp("Per-field validation errors, or a violated database constraint under `__all__`", error),
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(kind: FieldKind) -> FieldMeta {
        FieldMeta {
            name: "value",
            label: "Value",
            kind,
            max_length: None,
            max_digits: None,
            decimal_places: None,
            min_value: None,
            max_value: None,
            pattern: None,
            choices: &[],
            nullable: false,
            primary_key: false,
            auto: false,
            editable: true,
            blank: false,
            sortable: true,
            filterable: false,
            searchable: false,
            foreign_key: None,
            unique: false,
        }
    }

    #[test]
    fn field_schema_exposes_validator_constraints_without_changing_regex_dialects() {
        let mut integer = field(FieldKind::Integer);
        integer.min_value = Some("-2");
        integer.max_value = Some("8");
        let schema = field_schema(&integer);
        assert_eq!(schema["minimum"], -2);
        assert_eq!(schema["maximum"], 8);
        assert_eq!(schema["x-caravel-min-value"], "-2");

        let mut string = field(FieldKind::String);
        string.max_length = Some(20);
        string.pattern = Some("^[a-z]+$");
        let schema = field_schema(&string);
        assert_eq!(schema["x-caravel-rust-pattern"], "^[a-z]+$");
        assert!(schema.get("pattern").is_none());
    }

    #[test]
    fn filter_parameters_describe_repeated_exact_values_and_typed_ranges() {
        let integer = field(FieldKind::Integer);
        let exact = filter_parameter(&integer);
        assert_eq!(exact["name"], "filter.value");
        assert_eq!(exact["explode"], true);
        assert_eq!(exact["schema"]["type"], "array");
        assert_eq!(exact["schema"]["items"]["type"], "integer");

        let lower = range_filter_parameter(&integer, "gte", "Inclusive lower");
        assert_eq!(lower["name"], "filter.value__gte");
        assert_eq!(lower["schema"]["type"], "integer");
    }
}
