//! `HEAD`, `OPTIONS` and `Accept` handling for every route of a [`crate::RestRouter`].
//!
//! The answers come from the registered OpenAPI operations, i.e. from the same values that created the
//! routes: `Allow` lists the methods that are really served, and a request is refused with 406 only if none of
//! the media types the operation documents for success is acceptable. Nothing here touches the database.

use std::collections::{BTreeMap, HashMap};

use axum::extract::{MatchedPath, Request};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::Value;

use crate::RestError;

/// OpenAPI path-item keys that are HTTP methods, in the order `Allow` lists them.
pub(crate) const METHODS: [&str; 8] = ["get", "head", "post", "put", "patch", "delete", "trace", "options"];

/// What is registered on one path: method → documented success media types (`None` = nothing to negotiate).
#[derive(Default)]
struct Route(BTreeMap<String, Option<Vec<String>>>);

impl Route {
    /// `GET` implies `HEAD` (Axum serves it from the same handler) and `OPTIONS` is always answered.
    fn allow(&self) -> String {
        METHODS
            .into_iter()
            .filter(|m| {
                self.0.contains_key(*m) || *m == "options" || (*m == "head" && self.0.contains_key("get"))
            })
            .map(str::to_uppercase)
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn produces(&self, method: &Method) -> Option<&[String]> {
        self.0.get(&registered_method(method, |m| self.0.contains_key(m))).and_then(|p| p.as_deref())
    }
}

/// The registration that serves `method`: its own, or the `GET` one for a `HEAD` without its own.
pub(crate) fn registered_method(method: &Method, registered: impl Fn(&str) -> bool) -> String {
    if *method == Method::HEAD && !registered("head") {
        "get".to_owned()
    } else {
        method.as_str().to_lowercase()
    }
}

/// `/posts/{id}` and `/posts/{pk}` are the same route.
pub(crate) fn normalize(path: &str) -> String {
    path.split('/')
        .map(|seg| if seg.starts_with('{') && seg.ends_with('}') { "{}" } else { seg })
        .collect::<Vec<_>>()
        .join("/")
}

/// The normalized route a request matched, relative to the API base (`/` for the base itself).
pub(crate) fn matched_route(req: &Request, base: &str) -> Option<String> {
    let matched = req.extensions().get::<MatchedPath>()?.as_str();
    let relative = matched.strip_prefix(base).unwrap_or(matched);
    Some(normalize(if relative.is_empty() { "/" } else { relative }))
}

/// Every registered route, keyed by normalized path relative to the API base.
#[derive(Default)]
pub(crate) struct RouteTable {
    base: String,
    routes: HashMap<String, Route>,
}

impl RouteTable {
    pub(crate) fn new(base: &str) -> Self {
        Self { base: base.to_owned(), routes: HashMap::new() }
    }

    pub(crate) fn add(&mut self, path: &str, method: &str, operation: &Value) {
        self.routes
            .entry(normalize(path))
            .or_default()
            .0
            .insert(method.to_owned(), success_media_types(operation));
    }

    /// The `Allow` value for a documented path relative to the API base.
    pub(crate) fn allow(&self, path: &str) -> Option<String> {
        self.routes.get(&normalize(path)).map(Route::allow)
    }

    fn matched(&self, req: &Request) -> Option<&Route> {
        self.routes.get(&matched_route(req, &self.base)?)
    }
}

/// Media types of the documented 2xx responses. `None` when there is no body, or when the documentation does
/// not say (a `$ref` response): an undocumented type must not turn into a 406.
pub(crate) fn success_media_types(operation: &Value) -> Option<Vec<String>> {
    let mut types = vec![];
    for (status, response) in operation.get("responses")?.as_object()? {
        if !status.starts_with('2') {
            continue;
        }
        if response.get("$ref").is_some() {
            return None;
        }
        if let Some(content) = response.get("content").and_then(Value::as_object) {
            types.extend(content.keys().cloned());
        }
    }
    (!types.is_empty()).then_some(types)
}

/// `type/subtype` in lower case, without parameters.
fn essence(media_type: &str) -> Option<(String, String)> {
    let (t, s) = media_type.split(';').next()?.trim().split_once('/')?;
    let (t, s) = (t.trim().to_ascii_lowercase(), s.trim().to_ascii_lowercase());
    // `*/json` is not a media range.
    (!t.is_empty() && !s.is_empty() && (t != "*" || s == "*")).then_some((t, s))
}

/// The `q` parameter; a malformed weight makes the range unusable rather than preferred.
fn weight(range: &str) -> f32 {
    range
        .split(';')
        .skip(1)
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("q"))
        .map_or(1.0, |(_, v)| v.trim().parse().ok().filter(|q| (0.0..=1.0).contains(q)).unwrap_or(0.0))
}

/// RFC 9110 §12.5.1: does `Accept` allow at least one of `produced`? The most specific matching range decides
/// (so `application/json;q=0, */*` refuses JSON). No header, or an empty one, accepts everything. Parameters
/// other than `q` are ignored: `application/json; charset=utf-8` means JSON.
pub(crate) fn accepts(headers: &HeaderMap, produced: &[String]) -> bool {
    let values: Vec<_> =
        headers.get_all(header::ACCEPT).iter().map(|v| String::from_utf8_lossy(v.as_bytes())).collect();
    let mut items =
        values.iter().flat_map(|v| v.split(',')).map(str::trim).filter(|s| !s.is_empty()).peekable();
    if items.peek().is_none() {
        return true;
    }
    let ranges: Vec<_> = items.filter_map(|item| Some((essence(item)?, weight(item)))).collect();
    produced.iter().any(|p| {
        let Some((t, s)) = essence(p) else { return true };
        if s == "*" {
            // Documented as "some image" or "anything": only the handler knows.
            return true;
        }
        let best = ranges
            .iter()
            .filter_map(|((rt, rs), q)| {
                let specificity = match (rt.as_str(), rs.as_str()) {
                    ("*", _) => 0,
                    (rt, "*") if rt == t => 1,
                    (rt, rs) if rt == t && rs == s => 2,
                    _ => return None,
                };
                Some((specificity, *q))
            })
            .max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        best.is_some_and(|(_, q)| q > 0.0)
    })
}

/// 406 before the handler runs, so an unacceptable write changes nothing.
pub(crate) async fn negotiate(table: &RouteTable, req: Request, next: Next) -> Response {
    if let Some(produced) = table.matched(&req).and_then(|r| r.produces(req.method()))
        && !accepts(req.headers(), produced)
    {
        return RestError::NotAcceptable.into_response();
    }
    next.run(req).await
}

fn is_preflight(req: &Request) -> bool {
    req.headers().contains_key(header::ORIGIN)
        && req.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD)
}

/// Answers `OPTIONS` with 204 and `Allow`, and completes `Allow` on 405. `cors`: preflights belong to the CORS
/// layer. The method list is not secret (405 has always sent it), so no credentials are needed.
pub(crate) async fn options(table: &RouteTable, cors: bool, req: Request, next: Next) -> Response {
    let Some(route) = table.matched(&req) else { return next.run(req).await };
    let allow = HeaderValue::from_str(&route.allow()).expect("method names are valid header values");
    let own_handler = route.0.contains_key("options");
    let mut res = if *req.method() == Method::OPTIONS && !own_handler && !(cors && is_preflight(&req)) {
        StatusCode::NO_CONTENT.into_response()
    } else {
        let res = next.run(req).await;
        if res.status() != StatusCode::METHOD_NOT_ALLOWED {
            return res;
        }
        res
    };
    res.headers_mut().insert(header::ALLOW, allow);
    res
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn json_ok(accept: &[&[u8]]) -> bool {
        let mut h = HeaderMap::new();
        for a in accept {
            h.append(header::ACCEPT, HeaderValue::from_bytes(a).unwrap());
        }
        accepts(&h, &["application/json".into()])
    }

    #[test]
    fn accept_header_semantics() {
        assert!(json_ok(&[]));
        for ok in [
            "",
            " , ",
            "*/*",
            "application/*",
            "application/json",
            "APPLICATION/JSON",
            "application/json; charset=utf-8",
            "text/html, application/xhtml+xml, */*;q=0.8",
            "text/html;q=1, application/json;q=0.001",
            "*/*;q=0, application/json",
        ] {
            assert!(json_ok(&[ok.as_bytes()]), "{ok}");
        }
        for bad in [
            "text/html",
            "application/xml, text/*",
            "application/problem+json",
            "application/json;q=0",
            "application/json;q=0, */*",
            "application/*;q=0, */*",
            "*/*;q=0",
            "*/json",
            "json",
            "application/json;q=nan",
            "application/json;q=inf",
            "application/json;q=2",
            "application/json;q=-1",
            ";;;",
        ] {
            assert!(!json_ok(&[bad.as_bytes()]), "{bad}");
        }
        // Several header lines are one list; bytes that are not UTF-8 match nothing.
        assert!(json_ok(&[b"text/html", b"application/json"]));
        assert!(!json_ok(&[b"\xff\xfe/json"]));
    }

    #[test]
    fn only_documented_bodies_are_negotiated() {
        let types = |v: Value| success_media_types(&json!({ "responses": v }));
        assert_eq!(types(json!({"204": {"description": ""}})), None);
        assert_eq!(types(json!({"200": {"$ref": "#/components/responses/X"}})), None);
        assert_eq!(
            types(json!({"200": {"content": {"text/csv": {}}}, "404": {"content": {"text/html": {}}}})),
            Some(vec!["text/csv".into()])
        );
        // A wildcard in the documentation cannot be judged here.
        let mut h = HeaderMap::new();
        h.insert(header::ACCEPT, HeaderValue::from_static("text/html"));
        assert!(accepts(&h, &["image/*".into()]));
        assert!(!accepts(&h, &["image/png".into()]));
    }

    #[test]
    fn allow_lists_implied_methods() {
        let mut t = RouteTable::new("/api/v1");
        let op = json!({"responses": {}});
        for m in ["patch", "get", "delete"] {
            t.add("/notes/{id}", m, &op);
        }
        t.add("/notes/bulk", "patch", &op);
        assert_eq!(t.allow("/notes/{pk}").as_deref(), Some("GET, HEAD, PATCH, DELETE, OPTIONS"));
        assert_eq!(t.allow("/notes/bulk").as_deref(), Some("PATCH, OPTIONS"));
        assert_eq!(t.allow("/nowhere"), None);
    }

    #[test]
    fn param_names_do_not_matter_for_conflicts() {
        assert_eq!(normalize("/posts/{id}"), normalize("/posts/{pk}"));
        assert_ne!(normalize("/posts/{id}"), normalize("/posts/search"));
    }
}
