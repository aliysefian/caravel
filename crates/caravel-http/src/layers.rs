use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tower_http::trace::TraceLayer;

pub const BODY_LIMIT_BYTES: usize = 1024 * 1024;
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// For the routes of [`UploadRoutes`]: 5 MiB in this time need a third of a megabit per second.
pub const UPLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// The routes that may receive more than [`BODY_LIMIT_BYTES`], each with its own limit. Everything else keeps
/// the small limit, so an upload field somewhere does not make every endpoint accept large bodies.
#[derive(Debug, Clone, Default)]
pub struct UploadRoutes(Vec<(Method, Vec<Segment>, usize)>);

#[derive(Debug, Clone)]
enum Segment {
    Fixed(String),
    Any,
}

impl UploadRoutes {
    pub fn new() -> Self {
        Self::default()
    }

    /// Allow bodies of up to `max_body_bytes` for `method` on `path`, a full route path like
    /// `/api/v1/posts/{id}/cover`.
    pub fn allow(mut self, method: Method, path: &str, max_body_bytes: usize) -> Self {
        let segments = path
            .split('/')
            .map(|s| if s.starts_with('{') { Segment::Any } else { Segment::Fixed(s.to_owned()) })
            .collect();
        self.0.push((method, segments, max_body_bytes));
        self
    }

    fn limit(&self, method: &Method, path: &str) -> Option<usize> {
        self.0.iter().find_map(|(m, pattern, limit)| {
            let mut segments = path.split('/');
            let matches = m == method
                && pattern.iter().all(|p| match (p, segments.next()) {
                    (Segment::Fixed(p), Some(s)) => p == s,
                    (Segment::Any, Some(s)) => !s.is_empty(),
                    (_, None) => false,
                })
                && segments.next().is_none();
            matches.then_some(*limit)
        })
    }
}

/// Adds baseline hardening headers to every response. Handlers may set their
/// own `Cache-Control`; everything else is only added if absent.
pub async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    for (k, v) in [
        (
            "content-security-policy",
            "default-src 'self'; img-src 'self' data:; object-src 'none'; \
             base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
        ),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "same-origin"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cache-control", "no-store"),
    ] {
        h.entry(HeaderName::from_static(k)).or_insert(HeaderValue::from_static(v));
    }
    res
}

/// Tracing, body-size limit, request timeout and security headers.
pub fn apply_base_layers<S>(router: Router<S>) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    apply_base_layers_with_uploads(router, UploadRoutes::default())
}

/// As [`apply_base_layers`], with a larger body limit and [`UPLOAD_TIMEOUT`] on the given routes.
pub fn apply_base_layers_with_uploads<S>(router: Router<S>, uploads: UploadRoutes) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    let uploads = Arc::new(uploads);
    router
        .layer(axum::middleware::from_fn(move |req: Request, next: Next| bounded(uploads.clone(), req, next)))
        // Outside the limits above, so their own 413 and 408 responses carry the headers too.
        .layer(axum::middleware::from_fn(security_headers))
        // The path only: the query can hold a secret (the token of a password reset link).
        .layer(TraceLayer::new_for_http().make_span_with(
            |req: &Request| tracing::debug_span!("request", method = %req.method(), path = req.uri().path()),
        ))
}

async fn bounded(uploads: Arc<UploadRoutes>, req: Request, next: Next) -> Response {
    let (limit, timeout) = match uploads.limit(req.method(), req.uri().path()) {
        Some(limit) => (limit, UPLOAD_TIMEOUT),
        None => (BODY_LIMIT_BYTES, REQUEST_TIMEOUT),
    };
    let declared =
        req.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<usize>().ok());
    if declared.is_some_and(|length| length > limit) {
        return (StatusCode::PAYLOAD_TOO_LARGE, "length limit exceeded").into_response();
    }
    // Without a length (or with a wrong one), reading past the limit fails: extractors answer 413.
    let req = req.map(|body| Body::new(http_body_util::Limited::new(body, limit)));
    match tokio::time::timeout(timeout, next.run(req)).await {
        Ok(res) => res,
        Err(_) => StatusCode::REQUEST_TIMEOUT.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_listed_routes_have_a_larger_limit() {
        let routes = UploadRoutes::new().allow(Method::PUT, "/api/v1/posts/{id}/cover", 9);
        assert_eq!(routes.limit(&Method::PUT, "/api/v1/posts/5/cover"), Some(9));
        for (method, path) in [
            (Method::POST, "/api/v1/posts/5/cover"),
            (Method::PUT, "/api/v1/posts/5/cover/"),
            (Method::PUT, "/api/v1/posts/5/cover/x"),
            (Method::PUT, "/api/v1/posts//cover"),
            (Method::PUT, "/api/v1/posts/5"),
            (Method::PUT, "/api/v1/posts/5/covers"),
            (Method::PUT, "/x/api/v1/posts/5/cover"),
        ] {
            assert_eq!(routes.limit(&method, path), None, "{method} {path}");
        }
    }
}
