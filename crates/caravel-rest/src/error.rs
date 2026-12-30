//! REST errors as RFC 9457 Problem Details (`application/problem+json`).
//!
//! Every failure a REST endpoint can produce is a [`RestError`]. Internal errors never carry detail:
//! they are logged where they happen and the client only sees a generic problem.

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use caravel_core::{AdapterError, ValidationErrors};
use caravel_http::ApiError;
use serde::Serialize;
use utoipa::ToSchema;

pub const PROBLEM_CONTENT_TYPE: &str = "application/problem+json";

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RestError {
    /// 400: malformed request (bad JSON, bad query parameter, unknown filter/ordering field ...).
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    /// 422: well-formed JSON that failed validation.
    #[error("validation failed")]
    Validation(ValidationErrors),
    /// 401
    #[error("authentication required")]
    Unauthenticated,
    /// 403
    #[error("permission denied")]
    PermissionDenied,
    /// 404
    #[error("not found")]
    NotFound,
    /// 405
    #[error("method not allowed")]
    MethodNotAllowed,
    /// 406: no media type the operation produces is acceptable to the client.
    #[error("not acceptable")]
    NotAcceptable,
    /// 409: the write conflicts with existing data (e.g. a unique value is taken).
    #[error("conflict: {0}")]
    Conflict(String),
    /// 412: `If-Match` no longer matches the stored object.
    #[error("precondition failed")]
    PreconditionFailed,
    /// 428: a write needs an `If-Match` header.
    #[error("precondition required")]
    PreconditionRequired,
    #[error("payload too large")]
    PayloadTooLarge,
    #[error("unsupported media type")]
    UnsupportedMediaType,
    /// 415 of an upload endpoint.
    #[error("expected multipart/form-data")]
    ExpectedMultipart,
    /// 429
    #[error("rate limited")]
    RateLimited { retry_after_secs: u64 },
    /// 500. Never carries detail.
    #[error("internal error")]
    Internal,
}

impl RestError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidRequest(message.into())
    }

    /// A validation error with one field message.
    pub fn field(field: &str, message: impl Into<String>) -> Self {
        let mut e = ValidationErrors::new();
        e.add(field, message);
        Self::Validation(e)
    }

    /// Log a backend failure and return the opaque [`RestError::Internal`].
    pub fn internal(e: impl std::fmt::Display) -> Self {
        tracing::error!(error = %e, "rest internal error");
        Self::Internal
    }

    pub fn status(&self) -> StatusCode {
        match self {
            Self::InvalidRequest(_) => StatusCode::BAD_REQUEST,
            Self::Validation(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Self::Unauthenticated => StatusCode::UNAUTHORIZED,
            Self::PermissionDenied => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::MethodNotAllowed => StatusCode::METHOD_NOT_ALLOWED,
            Self::NotAcceptable => StatusCode::NOT_ACCEPTABLE,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::PreconditionFailed => StatusCode::PRECONDITION_FAILED,
            Self::PreconditionRequired => StatusCode::PRECONDITION_REQUIRED,
            Self::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::UnsupportedMediaType | Self::ExpectedMultipart => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Self::RateLimited { .. } => StatusCode::TOO_MANY_REQUESTS,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// Stable machine-readable slug; also the tail of the problem `type` URN.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid-request",
            Self::Validation(_) => "validation-error",
            Self::Unauthenticated => "authentication-required",
            Self::PermissionDenied => "permission-denied",
            Self::NotFound => "not-found",
            Self::MethodNotAllowed => "method-not-allowed",
            Self::NotAcceptable => "not-acceptable",
            Self::Conflict(_) => "conflict",
            Self::PreconditionFailed => "precondition-failed",
            Self::PreconditionRequired => "precondition-required",
            Self::PayloadTooLarge => "payload-too-large",
            Self::UnsupportedMediaType | Self::ExpectedMultipart => "unsupported-media-type",
            Self::RateLimited { .. } => "rate-limited",
            Self::Internal => "internal-error",
        }
    }

    fn title(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "Invalid request",
            Self::Validation(_) => "Validation failed",
            Self::Unauthenticated => "Authentication required",
            Self::PermissionDenied => "Permission denied",
            Self::NotFound => "Not found",
            Self::MethodNotAllowed => "Method not allowed",
            Self::NotAcceptable => "Not acceptable",
            Self::Conflict(_) => "Conflict",
            Self::PreconditionFailed => "Precondition failed",
            Self::PreconditionRequired => "Precondition required",
            Self::PayloadTooLarge => "Payload too large",
            Self::UnsupportedMediaType | Self::ExpectedMultipart => "Unsupported media type",
            Self::RateLimited { .. } => "Too many requests",
            Self::Internal => "Internal server error",
        }
    }

    /// Client-safe explanation. Only text written by the framework or by the application's validators.
    fn detail(&self) -> String {
        match self {
            Self::InvalidRequest(m) | Self::Conflict(m) => m.clone(),
            Self::Validation(_) => "The submitted data is invalid; see `errors`.".into(),
            Self::Unauthenticated => "Authentication is required to access this resource.".into(),
            Self::PermissionDenied => "You do not have permission to perform this action.".into(),
            Self::NotFound => "The requested resource does not exist.".into(),
            Self::MethodNotAllowed => "This HTTP method is not supported on this resource.".into(),
            Self::NotAcceptable => {
                "This resource cannot be represented in any media type allowed by the Accept header.".into()
            }
            Self::PreconditionFailed => {
                "The resource was changed by someone else since you read it. Fetch it again and retry.".into()
            }
            Self::PreconditionRequired => {
                "An If-Match header with the resource's current ETag is required for this write.".into()
            }
            Self::PayloadTooLarge => "The request body is too large.".into(),
            Self::UnsupportedMediaType => "Expected Content-Type: application/json.".into(),
            Self::ExpectedMultipart => "Expected Content-Type: multipart/form-data.".into(),
            Self::RateLimited { .. } => "Too many requests. Try again later.".into(),
            Self::Internal => "Something went wrong on the server.".into(),
        }
    }
}

/// The wire format. Documented in OpenAPI as `Problem`.
#[derive(Debug, Serialize, ToSchema)]
pub struct Problem {
    /// A URN identifying the problem type, e.g. `urn:caravel:problem:validation-error`.
    #[serde(rename = "type")]
    #[schema(rename = "type", example = "urn:caravel:problem:validation-error")]
    pub type_: String,
    #[schema(example = "Validation failed")]
    pub title: String,
    #[schema(example = 422)]
    pub status: u16,
    pub detail: String,
    /// Stable machine-readable code (the last segment of `type`).
    #[schema(example = "validation-error")]
    pub code: String,
    /// Field-level messages (validation errors only). Errors not tied to a field use the key `__all__`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<std::collections::BTreeMap<String, Vec<String>>>)]
    pub errors: Option<ValidationErrors>,
}

impl IntoResponse for RestError {
    fn into_response(self) -> Response {
        let status = self.status();
        let retry_after = match &self {
            Self::RateLimited { retry_after_secs } => Some(*retry_after_secs),
            _ => None,
        };
        let problem = Problem {
            type_: format!("urn:caravel:problem:{}", self.code()),
            title: self.title().into(),
            status: status.as_u16(),
            detail: self.detail(),
            code: self.code().into(),
            errors: match self {
                Self::Validation(v) => Some(v),
                _ => None,
            },
        };
        let mut res = (status, Json(problem)).into_response();
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(PROBLEM_CONTENT_TYPE));
        if let Some(secs) = retry_after.and_then(|s| HeaderValue::from_str(&s.to_string()).ok()) {
            res.headers_mut().insert(header::RETRY_AFTER, secs);
        }
        if status == StatusCode::UNAUTHORIZED {
            // No `WWW-Authenticate` scheme is advertised: the only credential is the session cookie.
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
        res
    }
}

impl From<ValidationErrors> for RestError {
    fn from(v: ValidationErrors) -> Self {
        Self::Validation(v)
    }
}

impl From<AdapterError> for RestError {
    fn from(e: AdapterError) -> Self {
        match e {
            AdapterError::Validation(v) => Self::Validation(v),
            AdapterError::NotFound => Self::NotFound,
            AdapterError::BadRequest(m) => Self::InvalidRequest(m),
            AdapterError::Conflict => Self::PreconditionFailed,
            AdapterError::Internal(_) => Self::Internal,
            // `AdapterError` is `#[non_exhaustive]`: a variant added in a future framework release
            // must fail closed, never leak detail.
            _ => Self::Internal,
        }
    }
}

/// Authentication failures from the shared [`caravel_http::Authenticator`].
impl From<ApiError> for RestError {
    fn from(e: ApiError) -> Self {
        match e {
            ApiError::Unauthorized => Self::Unauthenticated,
            ApiError::Forbidden(_) => Self::PermissionDenied,
            ApiError::TooManyRequests { retry_after_secs } => Self::RateLimited { retry_after_secs },
            ApiError::NotFound => Self::NotFound,
            ApiError::BadRequest(m) => Self::InvalidRequest(m),
            ApiError::Validation(v) => Self::Validation(v),
            ApiError::PreconditionFailed => Self::PreconditionFailed,
            ApiError::PreconditionRequired => Self::PreconditionRequired,
            ApiError::PayloadTooLarge => Self::PayloadTooLarge,
            ApiError::UnsupportedMediaType => Self::UnsupportedMediaType,
            ApiError::Internal => Self::Internal,
            // `ApiError` is `#[non_exhaustive]`: a variant added in a future framework release must
            // fail closed, never leak detail.
            _ => Self::Internal,
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;

    use super::*;

    async fn render(e: RestError) -> (StatusCode, String, serde_json::Value) {
        let res = e.into_response();
        let status = res.status();
        let ct = res.headers()[header::CONTENT_TYPE].to_str().unwrap().to_owned();
        let body = to_bytes(res.into_body(), 1 << 20).await.unwrap();
        (status, ct, serde_json::from_slice(&body).unwrap())
    }

    #[tokio::test]
    async fn problem_shape() {
        let (s, ct, b) = render(RestError::field("title", "too long")).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(ct, PROBLEM_CONTENT_TYPE);
        assert_eq!(b["type"], "urn:caravel:problem:validation-error");
        assert_eq!(b["status"], 422);
        assert_eq!(b["errors"]["title"][0], "too long");
    }

    #[tokio::test]
    async fn internal_has_no_detail_and_no_errors_key() {
        let (s, _, b) = render(RestError::internal("password=hunter2 at /srv/db")).await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!b.to_string().contains("hunter2"));
        assert!(b.get("errors").is_none());
    }

    #[tokio::test]
    async fn rate_limited_sets_retry_after() {
        let res = RestError::RateLimited { retry_after_secs: 7 }.into_response();
        assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(res.headers()[header::RETRY_AFTER], "7");
    }
}
