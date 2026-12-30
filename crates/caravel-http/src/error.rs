use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, Request};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use caravel_core::{AdapterError, ValidationErrors};
use serde::de::DeserializeOwned;
use serde_json::json;

/// Every error the API can return. Bodies look like
/// `{"error": {"code": "...", "message": "...", "fields": {...}}}`.
///
/// `Internal` never carries detail: it is logged where it happens and the
/// client only ever sees a generic message.
#[derive(Debug)]
#[non_exhaustive]
pub enum ApiError {
    Validation(ValidationErrors),
    BadRequest(String),
    Unauthorized,
    Forbidden(&'static str),
    NotFound,
    TooManyRequests {
        retry_after_secs: u64,
    },
    /// 412: the `If-Match` ETag no longer matches the stored record.
    PreconditionFailed,
    /// 428: a conditional header is mandatory for this write.
    PreconditionRequired,
    PayloadTooLarge,
    UnsupportedMediaType,
    /// 415 of an upload endpoint.
    ExpectedMultipart,
    Internal,
}

impl From<AdapterError> for ApiError {
    fn from(e: AdapterError) -> Self {
        match e {
            AdapterError::Validation(v) => ApiError::Validation(v),
            AdapterError::NotFound => ApiError::NotFound,
            AdapterError::Conflict => ApiError::PreconditionFailed,
            AdapterError::BadRequest(m) => ApiError::BadRequest(m),
            // Already logged by the adapter; deliberately drop the detail.
            AdapterError::Internal(_) => ApiError::Internal,
            // `AdapterError` is `#[non_exhaustive]`: a variant added in a future framework release
            // must fail closed here, never leak detail.
            _ => ApiError::Internal,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message, fields) = match self {
            ApiError::Validation(f) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_error",
                "The submitted data is invalid.".to_owned(),
                Some(f),
            ),
            ApiError::BadRequest(m) => (StatusCode::BAD_REQUEST, "bad_request", m, None),
            ApiError::Unauthorized => {
                (StatusCode::UNAUTHORIZED, "unauthorized", "Authentication required.".into(), None)
            }
            ApiError::Forbidden(m) => (StatusCode::FORBIDDEN, "forbidden", m.into(), None),
            ApiError::NotFound => (StatusCode::NOT_FOUND, "not_found", "Not found.".into(), None),
            ApiError::TooManyRequests { retry_after_secs } => {
                let mut r = error_body(
                    StatusCode::TOO_MANY_REQUESTS,
                    "rate_limited",
                    "Too many attempts. Try again later.".into(),
                    None,
                );
                if let Ok(v) = HeaderValue::from_str(&retry_after_secs.to_string()) {
                    r.headers_mut().insert(header::RETRY_AFTER, v);
                }
                return r;
            }
            ApiError::PreconditionFailed => (
                StatusCode::PRECONDITION_FAILED,
                "precondition_failed",
                "This record was changed by someone else since you loaded it. Reload and try again.".into(),
                None,
            ),
            ApiError::PreconditionRequired => (
                StatusCode::PRECONDITION_REQUIRED,
                "precondition_required",
                "An If-Match header with the record's current ETag is required.".into(),
                None,
            ),
            ApiError::PayloadTooLarge => {
                (StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large", "Request body too large.".into(), None)
            }
            ApiError::UnsupportedMediaType => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported_media_type",
                "Expected Content-Type: application/json.".into(),
                None,
            ),
            ApiError::ExpectedMultipart => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported_media_type",
                "Expected Content-Type: multipart/form-data.".into(),
                None,
            ),
            ApiError::Internal => {
                (StatusCode::INTERNAL_SERVER_ERROR, "internal_error", "Something went wrong.".into(), None)
            }
        };
        error_body(status, code, message, fields)
    }
}

fn error_body(status: StatusCode, code: &str, message: String, fields: Option<ValidationErrors>) -> Response {
    let mut error = json!({ "code": code, "message": message });
    if let Some(f) = fields {
        error["fields"] = serde_json::to_value(f).unwrap_or_default();
    }
    (status, Json(json!({ "error": error }))).into_response()
}

/// `axum::Json` with this crate's error format. Parser detail is not echoed.
pub struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, ApiError> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(v)) => Ok(ApiJson(v)),
            Err(JsonRejection::MissingJsonContentType(_)) => Err(ApiError::UnsupportedMediaType),
            Err(r) if r.status() == StatusCode::PAYLOAD_TOO_LARGE => Err(ApiError::PayloadTooLarge),
            Err(_) => Err(ApiError::BadRequest("Request body is not valid JSON for this endpoint.".into())),
        }
    }
}
