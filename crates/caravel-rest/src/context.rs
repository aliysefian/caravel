//! Per-request services and the extractors that function-based views use.

use std::sync::Arc;

use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use caravel_core::{RowCaller, ValidationErrors};
use caravel_http::{AuditEvent, AuditSink, Authenticator, Principal};
use serde::de::DeserializeOwned;
use utoipa::ToSchema;

use crate::RestError;
use crate::permission::{Access, Operation, Permission};
use crate::validate::{self, Validate};

/// Shared services every REST request needs. Installed by [`crate::RestRouter`] as a request extension, so
/// function-based views work with whatever router state the application uses.
#[derive(Clone)]
pub struct RestServices {
    pub authenticator: Arc<dyn Authenticator>,
    pub audit: Arc<dyn AuditSink>,
}

/// The caller, resolved by the shared [`Authenticator`]. `None` means anonymous.
///
/// Extracting it also enforces the session CSRF/`Origin` rules for unsafe methods (that is the
/// authenticator's job), so a handler cannot forget them. It does **not** decide access: follow it with
/// [`Caller::require`] (or [`Caller::require_authenticated`]).
#[derive(Debug, Clone)]
pub struct Caller(pub Option<Principal>);

impl Caller {
    pub fn principal(&self) -> Option<&Principal> {
        self.0.as_ref()
    }

    pub fn require_authenticated(&self) -> Result<&Principal, RestError> {
        self.0.as_ref().ok_or(RestError::Unauthenticated)
    }

    /// The row-policy view of this caller (ADR-0020). Anonymous callers become
    /// [`RowCaller::anonymous`], which matches no real owner.
    pub fn row_caller(&self) -> RowCaller {
        match &self.0 {
            Some(p) => RowCaller::new(p.is_superuser, p.id, p.username.clone()),
            None => RowCaller::anonymous(),
        }
    }

    /// Apply a policy. Anonymous + denied → 401, authenticated + denied → 403.
    pub fn require(
        &self,
        policy: &dyn Permission,
        resource: &str,
        operation: Operation,
    ) -> Result<(), RestError> {
        let access = Access { principal: self.0.as_ref(), resource, operation };
        if policy.allows(&access) {
            Ok(())
        } else if self.0.is_none() {
            Err(RestError::Unauthenticated)
        } else {
            Err(RestError::PermissionDenied)
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = RestError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, RestError> {
        let services = parts.extensions.get::<RestServices>().cloned().ok_or_else(|| {
            RestError::internal("RestServices missing: handler is not mounted through RestRouter")
        })?;
        let principal = services.authenticator.authenticate(parts).await?;
        Ok(Caller(principal))
    }
}

/// Write an audit entry for `caller` (no-op for anonymous callers).
pub async fn audit(
    services: &RestServices,
    caller: &Caller,
    event: &str,
    resource: &str,
    object_id: Option<i64>,
    detail: Option<serde_json::Value>,
) {
    let Some(p) = caller.principal() else { return };
    services
        .audit
        .record(AuditEvent {
            actor_id: Some(p.id),
            actor: p.username.clone(),
            event: event.to_owned(),
            resource: Some(resource.to_owned()),
            object_id,
            detail,
        })
        .await;
}

/// Store the audit entry on the same connection as the resource mutation.
pub async fn audit_in_transaction(
    services: &RestServices,
    caller: &Caller,
    txn: &sea_orm::DatabaseTransaction,
    event: &str,
    resource: &str,
    object_id: Option<i64>,
    detail: Option<serde_json::Value>,
) -> Result<(), RestError> {
    let Some(p) = caller.principal() else { return Ok(()) };
    services
        .audit
        .record_in_transaction(
            txn,
            AuditEvent {
                actor_id: Some(p.id),
                actor: p.username.clone(),
                event: event.to_owned(),
                resource: Some(resource.to_owned()),
                object_id,
                detail,
            },
        )
        .await
        .map_err(RestError::internal)
}

/// A validated JSON request body.
///
/// Rejections, in order: wrong `Content-Type` (415), too large (413), not JSON (400), not an object /
/// unknown or read-only field (422, field-level), wrong types (422), then the DTO's own [`Validate`] (422).
/// Parser internals are never echoed.
///
/// The set of writable fields comes from the DTO's OpenAPI schema (`#[schema(read_only)]` fields and
/// anything undeclared are refused), so the documented contract and the enforced contract cannot drift.
pub struct Body<T>(pub T);

impl<S, T> FromRequest<S> for Body<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate + ToSchema,
{
    type Rejection = RestError;

    async fn from_request(req: Request, _: &S) -> Result<Self, RestError> {
        parse_dto::<T>(read_json(req).await?).map(Body)
    }
}

/// Read the request body as a JSON value, with the framework's rejections (415 / 413 / 400).
pub async fn read_json(req: Request) -> Result<serde_json::Value, RestError> {
    match axum::Json::<serde_json::Value>::from_request(req, &()).await {
        Ok(axum::Json(v)) => Ok(v),
        Err(r) => Err(match r.status() {
            StatusCode::UNSUPPORTED_MEDIA_TYPE => RestError::UnsupportedMediaType,
            StatusCode::PAYLOAD_TOO_LARGE => RestError::PayloadTooLarge,
            _ => RestError::invalid("The request body is not valid JSON."),
        }),
    }
}

/// The JSON→DTO half of [`Body`], usable on its own.
pub fn parse_dto<T>(json: serde_json::Value) -> Result<T, RestError>
where
    T: DeserializeOwned + Validate + ToSchema,
{
    parse_dto_with(json, crate::schema::writable_fields::<T>().as_ref())
}

/// As [`parse_dto`], with the writable-field set computed once by the caller (ViewSets do this at registration).
pub fn parse_dto_with<T>(
    json: serde_json::Value,
    writable: Option<&std::collections::BTreeSet<String>>,
) -> Result<T, RestError>
where
    T: DeserializeOwned + Validate,
{
    let serde_json::Value::Object(map) = &json else {
        return Err(RestError::field(ValidationErrors::NON_FIELD, "Expected a JSON object."));
    };
    // Fail closed: if the DTO's writable fields cannot be derived (flatten / oneOf schemas) we cannot
    // promise mass-assignment protection, so refuse instead of guessing.
    let writable = writable.ok_or_else(|| {
        RestError::internal(format!("cannot derive writable fields of {}", std::any::type_name::<T>()))
    })?;
    let mut errors = ValidationErrors::new();
    // NUL bytes are valid JSON but not storable in PostgreSQL text columns; refuse them everywhere.
    for (key, value) in map {
        if contains_nul(value) {
            errors.add(key, "Null characters are not allowed.");
        }
    }
    for key in map.keys().filter(|k| !writable.contains(k.as_str())) {
        errors.add(key, "Unknown or read-only field.");
    }
    if !errors.is_empty() {
        return Err(RestError::Validation(errors));
    }
    let dto: T = serde_json::from_value(json).map_err(|e| {
        let msg = e.to_string();
        // serde appends " at line L column C"; drop the position, keep the type/field diagnosis.
        let msg = msg.split(" at line ").next().unwrap_or("").to_owned();
        // `missing field `title`` is reported against the field it names.
        match msg.strip_prefix("missing field `").and_then(|m| m.strip_suffix('`')) {
            Some(field) => RestError::field(field, "This field is required."),
            None => RestError::field(
                ValidationErrors::NON_FIELD,
                format!("The body does not match the schema: {msg}."),
            ),
        }
    })?;
    validate::run(&dto)?;
    Ok(dto)
}

fn contains_nul(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::String(s) => s.contains('\0'),
        serde_json::Value::Array(a) => a.iter().any(contains_nul),
        serde_json::Value::Object(m) => m.iter().any(|(k, v)| k.contains('\0') || contains_nul(v)),
        _ => false,
    }
}

/// Quoted `ETag` value for a record.
pub(crate) fn quote_etag(etag: &str) -> String {
    format!("\"{etag}\"")
}

/// Read `If-Match`. Strong, single value; `*` is refused (it would defeat the purpose).
pub(crate) fn if_match(headers: &axum::http::HeaderMap) -> Result<Option<String>, RestError> {
    let Some(v) = headers.get(header::IF_MATCH) else { return Ok(None) };
    let v = v.to_str().map_err(|_| RestError::invalid("Malformed If-Match header."))?.trim();
    let inner = v.strip_prefix('"').and_then(|s| s.strip_suffix('"'));
    match inner {
        Some(tag) if !tag.is_empty() && !tag.contains(',') => Ok(Some(tag.to_owned())),
        _ => Err(RestError::invalid("If-Match must be a single quoted strong ETag.")),
    }
}
