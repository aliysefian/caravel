use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use caravel_http::ApiError;

/// An error answered with a small, generic HTML page. The visitor sees the status and a fixed sentence for it:
/// no template name, field, value or internal message ever appears.
///
/// Built from an [`ApiError`], so handlers can use `?` on anything that converts into one:
///
/// ```
/// # use caravel_http::ApiError;
/// # use caravel_web::PageError;
/// let not_found: PageError = ApiError::NotFound.into();
/// ```
#[derive(Debug)]
pub struct PageError {
    status: StatusCode,
    retry_after: Option<HeaderValue>,
}

impl PageError {
    pub(crate) fn new(status: StatusCode) -> Self {
        Self { status, retry_after: None }
    }

    pub fn status(&self) -> StatusCode {
        self.status
    }
}

impl From<ApiError> for PageError {
    fn from(e: ApiError) -> Self {
        // `ApiError` owns the mapping to statuses; its JSON body is dropped here.
        let res = e.into_response();
        Self { status: res.status(), retry_after: res.headers().get(header::RETRY_AFTER).cloned() }
    }
}

impl IntoResponse for PageError {
    fn into_response(self) -> Response {
        let text = match self.status {
            StatusCode::BAD_REQUEST => "The request could not be understood.",
            StatusCode::UNAUTHORIZED => "You need to sign in to see this page.",
            StatusCode::FORBIDDEN => {
                "This request was refused. If you sent a form, open its page again and resend it."
            }
            StatusCode::NOT_FOUND => "There is no page at this address.",
            StatusCode::METHOD_NOT_ALLOWED => "This address does not accept this kind of request.",
            StatusCode::PAYLOAD_TOO_LARGE => "The submitted data is too large.",
            StatusCode::UNSUPPORTED_MEDIA_TYPE => "The data was sent in a format this page does not accept.",
            StatusCode::UNPROCESSABLE_ENTITY => "The submitted data is invalid.",
            StatusCode::TOO_MANY_REQUESTS => "Too many attempts. Try again later.",
            s if s.is_client_error() => "The request was refused.",
            _ => "Something went wrong.",
        };
        let title = self.status.canonical_reason().unwrap_or("Error");
        let html = format!(
            "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{title}</title>\n\
             </head>\n<body>\n<main>\n<h1>{title}</h1>\n<p>{text}</p>\n<p><a href=\"/\">Home</a></p>\n\
             </main>\n</body>\n</html>\n"
        );
        let mut res = html_response(self.status, html);
        if let Some(v) = self.retry_after {
            res.headers_mut().insert(header::RETRY_AFTER, v);
        }
        res
    }
}

/// Never cacheable: a page may depend on who asked for it, and may carry their CSRF token.
pub(crate) fn html_response(status: StatusCode, html: String) -> Response {
    let headers = [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")];
    (status, headers, html).into_response()
}
