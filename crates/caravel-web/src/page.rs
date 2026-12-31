use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{FromRef, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use caravel_http::{ApiError, Authenticator, Principal, is_cross_site};
use minijinja::Value;
use minijinja::value::Serde;
use serde::Serialize;

use crate::error::html_response;
use crate::form::CSRF_FIELD;
use crate::{PageError, Templates};

/// Context keys [`Page`] fills in itself.
const RESERVED: [&str; 2] = ["caller", "csrf_input"];

/// What page handlers share. Put it in the router's state (`Web: FromRef<S>`); cheap to clone.
#[derive(Clone)]
pub struct Web(Arc<Inner>);

struct Inner {
    templates: Templates,
    authenticator: Arc<dyn Authenticator>,
    trusted_origins: Vec<String>,
}

impl Web {
    /// `authenticator` is the single authority on sessions and CSRF tokens (`AdminSite::authenticator()`).
    /// `trusted_origins` are extra `Origin`s that may post forms without a session; pass the admin's list
    /// (`AdminConfig::trusted_origins`) so both surfaces agree.
    pub fn new(
        templates: Templates,
        authenticator: Arc<dyn Authenticator>,
        trusted_origins: Vec<String>,
    ) -> Self {
        Self(Arc::new(Inner { templates, authenticator, trusted_origins }))
    }

    pub(crate) fn templates(&self) -> &Templates {
        &self.0.templates
    }

    /// Who is asking? Fails if the authenticator refuses the request, or if an anonymous state-changing request
    /// comes from another site.
    pub(crate) async fn visitor(&self, parts: &Parts) -> Result<Visitor, PageError> {
        let principal = match self.0.authenticator.authenticate(parts).await {
            Ok(principal) => principal,
            // An expired session cookie must not lock its owner out of public pages: they are signed out.
            // An invalid `Authorization` header was sent on purpose and stays an error.
            Err(ApiError::Unauthorized) if !parts.headers.contains_key(header::AUTHORIZATION) => None,
            Err(e) => return Err(e.into()),
        };
        let safe = matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS);
        if !safe && principal.is_none() && is_cross_site(&parts.headers, &self.0.trusted_origins) {
            return Err(ApiError::Forbidden("Cross-origin request rejected.").into());
        }
        Ok(Visitor { web: self.clone(), principal })
    }
}

/// The caller of a page request, signed in or not. Extract it in `GET` handlers; for a `POST`ed form it comes with
/// [`Form`](crate::Form), which has to read the CSRF token from the body first.
pub struct Visitor {
    web: Web,
    principal: Option<Principal>,
}

impl Visitor {
    /// `None` for an anonymous visitor.
    pub fn principal(&self) -> Option<&Principal> {
        self.principal.as_ref()
    }

    /// Start a page for this visitor, rendered from the named template.
    pub fn page(&self, template: &'static str) -> Page {
        Page {
            web: self.web.clone(),
            principal: self.principal.clone(),
            template,
            status: StatusCode::OK,
            context: BTreeMap::new(),
        }
    }
}

impl<S> FromRequestParts<S> for Visitor
where
    S: Send + Sync,
    Web: FromRef<S>,
{
    type Rejection = PageError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, PageError> {
        Web::from_ref(state).visitor(parts).await
    }
}

/// An HTML response rendered for one [`Visitor`]. It is never cacheable, and a template that fails to render becomes
/// a generic 500 page (the reason goes to the log).
///
/// Besides the values given to [`Page::with`], a template sees:
///
/// * `caller`: `none`, or an object with `id`, `username` and `is_superuser`;
/// * `csrf_input`: the hidden form field with the caller's CSRF token, empty for callers who have none. Every
///   `<form method="post">` must contain `{{ csrf_input }}`.
#[must_use = "a page does nothing until it is returned from a handler"]
pub struct Page {
    web: Web,
    principal: Option<Principal>,
    template: &'static str,
    status: StatusCode,
    context: BTreeMap<&'static str, Value>,
}

impl Page {
    /// Make `value` available to the template as `key`. Everything serialized here can be shown by the template, so
    /// pass what the page needs rather than whole records with private columns.
    pub fn with(mut self, key: &'static str, value: impl Serialize) -> Self {
        self.context.insert(key, Value::from(Serde(value)));
        self
    }

    /// Answer with another status than 200, e.g. 422 for a form with errors.
    pub fn status(mut self, status: StatusCode) -> Self {
        self.status = status;
        self
    }
}

#[derive(Serialize)]
struct Caller<'a> {
    id: i64,
    username: &'a str,
    is_superuser: bool,
}

fn csrf_input(principal: Option<&Principal>) -> Value {
    let token = principal.and_then(Principal::csrf_token);
    Value::from_safe_string(token.map_or_else(String::new, |token| {
        let token = minijinja::HtmlEscape(token);
        format!("<input type=\"hidden\" name=\"{CSRF_FIELD}\" value=\"{token}\">")
    }))
}

impl IntoResponse for Page {
    fn into_response(mut self) -> Response {
        if let Some(key) = RESERVED.iter().find(|k| self.context.contains_key(*k)) {
            tracing::error!(template = self.template, key, "a page may not replace this context key");
            return PageError::new(StatusCode::INTERNAL_SERVER_ERROR).into_response();
        }
        let principal = self.principal.as_ref();
        let caller =
            principal.map(|p| Caller { id: p.id, username: &p.username, is_superuser: p.is_superuser });
        self.context.insert("caller", Value::from(Serde(caller)));
        self.context.insert("csrf_input", csrf_input(principal));
        match self.web.0.templates.render(self.template, Value::from(self.context)) {
            Ok(html) => html_response(self.status, html),
            Err(_) => PageError::new(StatusCode::INTERNAL_SERVER_ERROR).into_response(),
        }
    }
}

/// `303 See Other` to a path on this site: the answer to a successful form, so that reloading does not send it again.
///
/// `path` must be an absolute path (`/posts/1#comments`), already percent-encoded. Anything that a browser could
/// resolve to another site (`//host`, `/\host`, a scheme, control characters) is a 400, so a target taken from the
/// request cannot become an open redirect.
pub fn see_other(path: &str) -> Result<Response, PageError> {
    if is_local_path(path) {
        Ok(Redirect::to(path).into_response())
    } else {
        Err(PageError::new(StatusCode::BAD_REQUEST))
    }
}

/// Whether a browser resolves `path` on this site, whatever it contains.
pub(crate) fn is_local_path(path: &str) -> bool {
    let mut bytes = path.bytes();
    bytes.next() == Some(b'/')
        && !matches!(bytes.next(), Some(b'/' | b'\\'))
        && path.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_stay_on_this_site() {
        for ok in ["/", "/posts/1", "/posts/1#comments", "/a?next=https://x.test/"] {
            let res = see_other(ok).unwrap();
            assert_eq!(res.status(), StatusCode::SEE_OTHER);
            assert_eq!(res.headers()[header::LOCATION], ok);
        }
        for bad in [
            "",
            "posts/1",
            "https://evil.test/",
            "//evil.test/",
            "/\\evil.test/",
            "\\\\evil.test",
            "/\t/evil.test/",
            "/\n/evil.test/",
            " //evil.test",
            "javascript:alert(1)",
            "/a\r\nSet-Cookie: x=1",
            "/a\\b",
            "/caf\u{e9}",
        ] {
            assert_eq!(see_other(bad).unwrap_err().status(), StatusCode::BAD_REQUEST, "{bad:?}");
        }
    }
}
