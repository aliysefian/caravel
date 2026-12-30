//! `RestRouter`: one registration mechanism for HTTP routes **and** OpenAPI operations.
//!
//! Every endpoint, whether a function-based view (`routes!(handler)`) or part of a ViewSet, is a
//! `utoipa_axum::UtoipaMethodRouter`: the Axum method router and the OpenAPI path item travel together, so
//! the served routes and the documented operations cannot drift apart. [`RestRouter::build`] validates
//! them (route conflicts, duplicate operation ids), mounts them under `prefix[/version]`, and derives the
//! OpenAPI document from the very same values.

use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Extension;
use axum::Router;
use axum::extract::{ConnectInfo, Request};
use axum::http::{HeaderName, HeaderValue, Method, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use caravel_http::media::{MAX_FILE_BYTES, MULTIPART_OVERHEAD_BYTES};
use caravel_http::{AuditSink, Authenticator, RateLimit, UploadRoutes, apply_base_layers_with_uploads};
use serde_json::{Value, json};
use tower_http::cors::CorsLayer;
use utoipa::openapi::OpenApi;
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouter};
use utoipa_swagger_ui::{Config, SwaggerUi};

use crate::context::{Caller, RestServices};
use crate::error::Problem;
use crate::negotiation::{self, METHODS, RouteTable, matched_route, normalize, registered_method};
use crate::permission::{All, IsAdmin, IsAuthenticated, Operation, Permission};
use crate::schema::Schemas;
use crate::{RestError, ViewSet, viewset::ModelResource};

/// An operation with this OpenAPI extension accepts bodies of that many bytes instead of the framework's 1 MiB. The
/// upload endpoints of a ViewSet declare it; a function-based view can too:
/// `extensions(("x-max-body-bytes" = json!(8_000_000)))`.
pub const MAX_BODY_EXTENSION: &str = "x-max-body-bytes";

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BuildError {
    #[error("route conflict: {method} {path} is registered more than once")]
    RouteConflict { method: String, path: String },
    #[error("operation id '{0}' is used by more than one operation")]
    DuplicateOperationId(String),
    #[error("invalid configuration: {0}")]
    Invalid(String),
}

/// How trailing slashes are treated. The non-canonical form is a 404 problem (no silent redirects).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrailingSlash {
    /// `/posts` and `/posts/{id}` (default).
    #[default]
    Never,
    /// `/posts/` and `/posts/{id}/` (Django style).
    Always,
}

/// Who may fetch the OpenAPI document. The Swagger UI page itself is static (no data) and is served to
/// everyone when enabled; the document is what describes the API, so that is what the policy protects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocsAccess {
    Public,
    /// Any signed-in user (default).
    Authenticated,
    /// Superusers only.
    Admin,
}

#[derive(Debug, Clone)]
pub struct DocsConfig {
    /// `false` removes both the UI and the document (404). Use this in production if the API is not public.
    pub enabled: bool,
    pub ui_path: String,
    pub spec_path: String,
    pub access: DocsAccess,
}

impl Default for DocsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            ui_path: "/docs".into(),
            spec_path: "/openapi.json".into(),
            access: DocsAccess::Authenticated,
        }
    }
}

impl DocsConfig {
    pub fn disabled() -> Self {
        Self { enabled: false, ..Self::default() }
    }
}

#[derive(Debug, Clone)]
pub struct RestConfig {
    pub title: String,
    pub description: Option<String>,
    /// Path prefix of the API, e.g. `/api`. Required (Axum cannot nest at the root).
    pub prefix: String,
    /// Optional URL version segment, e.g. `v1` → `/api/v1/...`.
    pub version: Option<String>,
    /// `info.version` of the OpenAPI document.
    pub api_version: String,
    pub trailing_slash: TrailingSlash,
    pub docs: DocsConfig,
    /// Documentation only: the cookie the admin's session uses (shown as the `sessionCookie` scheme).
    pub session_cookie_name: String,
    /// Documentation only: the header the CSRF token goes in.
    pub csrf_header: String,
    /// Opt-in browser access from exactly these origins (no wildcard or reflected Origin).
    pub cors_origins: Vec<String>,
    /// Limits are matched against registered methods and paths, relative to `prefix[/version]`.
    pub rate_limits: Vec<RouteLimit>,
}

/// A separate request budget for one REST operation. Share a `RedisRateLimiter` across processes
/// or use `RateLimiter` for a process-local budget; the route and peer IP are included in the key.
#[derive(Clone)]
pub struct RouteLimit {
    pub method: Method,
    pub path: String,
    pub limiter: Arc<dyn RateLimit>,
}

impl std::fmt::Debug for RouteLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RouteLimit").field("method", &self.method).field("path", &self.path).finish()
    }
}

impl Default for RestConfig {
    fn default() -> Self {
        Self {
            title: "Caravel REST API".into(),
            description: None,
            prefix: "/api".into(),
            version: Some("v1".into()),
            api_version: "1.0.0".into(),
            trailing_slash: TrailingSlash::Never,
            docs: DocsConfig::default(),
            session_cookie_name: "caravel_admin_session".into(),
            csrf_header: "X-CSRF-Token".into(),
            cors_origins: Vec::new(),
            rate_limits: Vec::new(),
        }
    }
}

impl RestConfig {
    fn base_path(&self) -> Result<String, BuildError> {
        let valid = |s: &str| !s.is_empty() && !s.contains(['{', '}', '?', '#']) && !s.contains("//");
        if !self.prefix.starts_with('/')
            || self.prefix.len() < 2
            || self.prefix.ends_with('/')
            || !valid(&self.prefix)
        {
            return Err(BuildError::Invalid(
                "prefix must look like \"/api\" (leading slash, no trailing slash)".into(),
            ));
        }
        match &self.version {
            None => Ok(self.prefix.clone()),
            Some(v)
                if !v.is_empty()
                    && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) =>
            {
                Ok(format!("{}/{}", self.prefix, v))
            }
            Some(_) => {
                Err(BuildError::Invalid("version may contain only letters, digits, '.', '-' and '_'".into()))
            }
        }
    }
}

/// Collects endpoints. Cheap to build and nest; nothing is validated until [`RestRouter::build`].
pub struct RestRouter<S = ()> {
    endpoints: Vec<UtoipaMethodRouter<S>>,
    errors: Vec<BuildError>,
}

impl<S: Clone + Send + Sync + 'static> Default for RestRouter<S> {
    fn default() -> Self {
        Self { endpoints: vec![], errors: vec![] }
    }
}

impl<S: Clone + Send + Sync + 'static> RestRouter<S> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register function-based views: `router.routes(utoipa_axum::routes!(list_things, create_thing))`.
    /// The handler's `#[utoipa::path(...)]` is the documentation; its `path` is relative to the API base.
    pub fn routes(mut self, endpoint: UtoipaMethodRouter<S>) -> Self {
        self.endpoints.push(endpoint);
        self
    }

    /// Register a ViewSet (or generic view): its CRUD endpoints and custom actions.
    pub fn viewset<R: ModelResource>(mut self, viewset: ViewSet<R>) -> Self {
        match viewset.endpoints_for() {
            Ok(eps) => {
                for (schemas, paths, mr) in eps {
                    self.endpoints.push((schemas, paths, mr.with_state(())));
                }
            }
            Err(e) => self.errors.push(e),
        }
        self
    }

    /// Combine another router's endpoints with this one's (same prefix; conflicts are reported by `build`).
    pub fn merge(mut self, other: RestRouter<S>) -> Self {
        self.errors.extend(other.errors);
        self.endpoints.extend(other.endpoints);
        self
    }

    /// Mount another router's endpoints under `prefix` (e.g. `/blog`).
    pub fn nest(mut self, prefix: &str, other: RestRouter<S>) -> Self {
        if !prefix.starts_with('/') || prefix.ends_with('/') || prefix.len() < 2 {
            self.errors.push(BuildError::Invalid(format!("nest prefix '{prefix}' must look like \"/blog\"")));
            return self;
        }
        self.errors.extend(other.errors);
        for (schemas, mut paths, mr) in other.endpoints {
            paths.paths = std::mem::take(&mut paths.paths)
                .into_iter()
                .map(|(p, item)| (format!("{prefix}{}", if p == "/" { "" } else { &p }), item))
                .collect();
            self.endpoints.push((schemas, paths, mr));
        }
        self
    }

    /// Validate, mount and document everything.
    pub fn build(
        self,
        config: &RestConfig,
        authenticator: Arc<dyn Authenticator>,
        audit: Arc<dyn AuditSink>,
    ) -> Result<RestApi<S>, Vec<BuildError>> {
        let mut errors = self.errors;
        let base = match config.base_path() {
            Ok(b) => b,
            Err(e) => {
                errors.push(e);
                String::new()
            }
        };
        if config.docs.enabled && !base.is_empty() {
            let (ui, spec) = (&config.docs.ui_path, &config.docs.spec_path);
            let valid = |p: &String| {
                p.starts_with('/')
                    && p.len() > 1
                    && !p.ends_with('/')
                    && !p.contains(['{', '}', '*', '?', '#'])
            };
            for (what, p) in [("docs.ui_path", ui), ("docs.spec_path", spec)] {
                if !valid(p) {
                    errors.push(BuildError::Invalid(format!(
                        "{what} '{p}' must look like \"/docs\" (leading slash, no trailing slash)"
                    )));
                } else if *p == base || p.starts_with(&format!("{base}/")) {
                    errors.push(BuildError::Invalid(format!(
                        "{what} '{p}' lies inside the API prefix '{base}'"
                    )));
                }
            }
            if ui == spec || spec.starts_with(&format!("{ui}/")) {
                errors.push(BuildError::Invalid(
                    "docs.spec_path must not equal or lie under docs.ui_path".into(),
                ));
            }
        }
        let mut origins = Vec::new();
        for origin in &config.cors_origins {
            let parsed = origin.parse::<Uri>();
            let valid = parsed.as_ref().is_ok_and(|uri| {
                matches!(uri.scheme_str(), Some("http" | "https"))
                    && uri.host().is_some()
                    && uri.path() == "/"
                    && !origin.ends_with('/')
                    && !origin.contains('@')
                    && uri.query().is_none()
            });
            match (valid, HeaderValue::from_str(origin)) {
                (true, Ok(value)) => origins.push(value),
                _ => errors.push(BuildError::Invalid(format!("invalid CORS origin '{origin}'"))),
            }
        }
        let services = RestServices { authenticator, audit };

        let mut seen_routes = BTreeSet::new();
        let mut seen_ops = BTreeSet::new();
        let mut table = RouteTable::new(&base);
        let mut uploads = UploadRoutes::new();
        let mut inner = OpenApiRouter::<S>::with_openapi(OpenApi::default());
        for (schemas, mut paths, mr) in self.endpoints {
            paths.paths = std::mem::take(&mut paths.paths)
                .into_iter()
                .map(|(p, item)| (apply_slash(&p, config.trailing_slash), item))
                .collect();
            for (path, item) in &paths.paths {
                let doc = serde_json::to_value(item).unwrap_or_default();
                for method in METHODS.iter().filter(|m| doc.get(**m).is_some()) {
                    if !seen_routes.insert(((*method).to_owned(), normalize(path))) {
                        errors.push(BuildError::RouteConflict {
                            method: method.to_uppercase(),
                            path: format!("{base}{path}"),
                        });
                    }
                    table.add(path, method, &doc[*method]);
                    if let Some(max) = doc[*method].get(MAX_BODY_EXTENSION) {
                        let max = max.as_u64().and_then(|n| usize::try_from(n).ok());
                        let verb = Method::from_bytes(method.to_uppercase().as_bytes());
                        match (max.filter(|n| *n <= MAX_FILE_BYTES + MULTIPART_OVERHEAD_BYTES), verb) {
                            (Some(max), Ok(verb)) => {
                                uploads = uploads.allow(verb, &format!("{base}{path}"), max);
                            }
                            _ => errors.push(BuildError::Invalid(format!(
                                "{MAX_BODY_EXTENSION} of {} {base}{path} must be an integer of at most 32 MiB",
                                method.to_uppercase()
                            ))),
                        }
                    }
                    match doc[*method].get("operationId").and_then(Value::as_str) {
                        Some(id) if !seen_ops.insert(id.to_owned()) => {
                            errors.push(BuildError::DuplicateOperationId(id.to_owned()))
                        }
                        Some(_) => {}
                        None => errors.push(BuildError::Invalid(format!(
                            "{} {base}{path} has no operationId (add `operation_id = \"...\"` to #[utoipa::path])",
                            method.to_uppercase()
                        ))),
                    }
                }
            }
            if errors.is_empty() {
                inner = inner.routes((schemas, paths, mr));
            }
        }
        let mut limits = HashMap::new();
        for rule in &config.rate_limits {
            let path = normalize(&apply_slash(&rule.path, config.trailing_slash));
            let method = rule.method.as_str().to_lowercase();
            if !seen_routes.contains(&(method.clone(), path.clone())) {
                errors.push(BuildError::Invalid(format!(
                    "rate limit targets unknown route: {} {path}",
                    rule.method
                )));
            } else if limits.insert((method, path), rule.limiter.clone()).is_some() {
                errors.push(BuildError::Invalid(format!(
                    "duplicate rate limit: {} {}",
                    rule.method, rule.path
                )));
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }

        let inner = inner
            .fallback(|| async { RestError::NotFound.into_response() })
            .layer(Extension(services.clone()));
        let (mut inner_router, inner_doc) = inner.split_for_parts();
        inner_router = inner_router
            .method_not_allowed_fallback(|| async { RestError::MethodNotAllowed.into_response() });

        if !limits.is_empty() {
            let limits = Arc::new(limits);
            let prefix = base.clone();
            inner_router = inner_router.layer(axum::middleware::from_fn(move |req: Request, next: Next| {
                let limits = limits.clone();
                let prefix = prefix.clone();
                async move {
                    if let Some(path) = matched_route(&req, &prefix) {
                        // HEAD runs the GET handler, so it spends the GET budget.
                        let method = registered_method(req.method(), |m| {
                            limits.contains_key(&(m.to_owned(), path.clone()))
                        });
                        if let Some(limiter) = limits.get(&(method.clone(), path.clone())) {
                            // Never trust forwarded addresses: proxies must budget their own clients upstream.
                            let peer = req
                                .extensions()
                                .get::<ConnectInfo<SocketAddr>>()
                                .map_or_else(|| "unknown".to_owned(), |addr| addr.0.ip().to_string());
                            if let Err(retry) =
                                limiter.check(&format!("{}:{path}:{peer}", method.to_uppercase())).await
                            {
                                return RestError::RateLimited { retry_after_secs: retry.as_secs().max(1) }
                                    .into_response();
                            }
                        }
                    }
                    next.run(req).await
                }
            }));
        }
        let table = Arc::new(table);
        let negotiated = table.clone();
        inner_router = inner_router.layer(axum::middleware::from_fn(move |req: Request, next: Next| {
            let table = negotiated.clone();
            async move { negotiation::negotiate(&table, req, next).await }
        }));
        let cors = !origins.is_empty();
        if cors {
            inner_router = inner_router.layer(
                CorsLayer::new()
                    .allow_origin(origins)
                    .allow_credentials(true)
                    .allow_methods([Method::GET, Method::POST, Method::PUT, Method::PATCH, Method::DELETE])
                    .allow_headers([
                        header::ACCEPT,
                        header::CONTENT_TYPE,
                        header::IF_MATCH,
                        HeaderName::from_static("x-csrf-token"),
                    ])
                    .expose_headers([header::ETAG, header::RETRY_AFTER])
                    .max_age(Duration::from_secs(600)),
            );
        }

        // Outside CORS, whose layer would answer every OPTIONS request itself.
        let answered = table.clone();
        inner_router = inner_router.layer(axum::middleware::from_fn(move |req: Request, next: Next| {
            let table = answered.clone();
            async move { negotiation::options(&table, cors, req, next).await }
        }));

        let doc = document(config, &base, &table, services.authenticator.accepts_bearer(), inner_doc);
        let doc = Arc::new(doc);

        let mut router: Router<S> = Router::new().nest(&base, inner_router);
        if config.docs.enabled {
            router = router.merge(docs_router::<S>(config, doc.clone(), services));
        }
        Ok(RestApi { router: apply_base_layers_with_uploads(router, uploads), openapi: doc })
    }
}

/// A built REST API: the Axum router (with the framework's base layers) and its OpenAPI document.
pub struct RestApi<S = ()> {
    pub router: Router<S>,
    pub openapi: Arc<OpenApi>,
}

impl<S> RestApi<S> {
    /// The OpenAPI document as pretty JSON (what `/openapi.json` serves).
    pub fn openapi_json(&self) -> String {
        self.openapi.to_pretty_json().expect("OpenAPI document serializes")
    }
}

fn apply_slash(path: &str, mode: TrailingSlash) -> String {
    match mode {
        TrailingSlash::Never => {
            if path.len() > 1 {
                path.trim_end_matches('/').to_owned()
            } else {
                path.to_owned()
            }
        }
        TrailingSlash::Always => {
            if path.ends_with('/') {
                path.to_owned()
            } else {
                format!("{path}/")
            }
        }
    }
}

/// Assemble the final document: prefix paths, add info, security schemes, the `Problem` schema.
fn document(config: &RestConfig, base: &str, table: &RouteTable, bearer: bool, inner: OpenApi) -> OpenApi {
    let mut value = serde_json::to_value(&inner).expect("serializable");
    let paths: serde_json::Map<String, Value> = value["paths"]
        .as_object()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|(p, mut item)| {
            describe_negotiation(&mut item, table.allow(&p));
            if bearer {
                offer_bearer(&mut item);
            }
            (if p == "/" { base.to_owned() } else { format!("{base}{p}") }, item)
        })
        .collect();
    value["paths"] = Value::Object(paths);
    value["info"] = json!({
        "title": config.title,
        "version": config.api_version,
    });
    if let Some(d) = &config.description {
        value["info"]["description"] = json!(d);
    }
    let mut schemas = Schemas::new();
    schemas.add::<Problem>();
    let comps = value.as_object_mut().expect("object").entry("components").or_insert_with(|| json!({}));
    let comp_schemas = comps.as_object_mut().expect("object").entry("schemas").or_insert_with(|| json!({}));
    for (name, schema) in schemas.into_vec() {
        comp_schemas[name] = serde_json::to_value(schema).expect("serializable");
    }
    comps["securitySchemes"] = json!({
        "sessionCookie": {
            "type": "apiKey", "in": "cookie", "name": config.session_cookie_name,
            "description": "Session cookie set by the admin login (`POST /admin/api/login`). Browsers send it automatically; Swagger UI cannot set it."
        },
        "csrfToken": {
            "type": "apiKey", "in": "header", "name": config.csrf_header,
            "description": "CSRF token returned by the admin login. Required on every state-changing request made with the session cookie."
        }
    });
    if bearer {
        value["components"]["securitySchemes"]["bearerToken"] = json!({
            "type": "http", "scheme": "bearer",
            "description": "API token, sent as `Authorization: Bearer <token>`. It acts as its owner and needs no CSRF token. Do not combine it with the session cookie: a request carrying both is refused with 400."
        });
    }
    serde_json::from_value(value).expect("assembled document is a valid OpenAPI document")
}

/// Wherever the session is accepted a bearer token is too: one authenticator resolves the caller for generated
/// and function-based views alike, so the alternative is added here rather than declared by each of them.
fn offer_bearer(item: &mut Value) {
    for method in METHODS {
        let Some(security) = item.get_mut(method).and_then(|op| op.get_mut("security")?.as_array_mut())
        else {
            continue;
        };
        let has = |scheme: &str| security.iter().any(|req| req.get(scheme).is_some());
        if has("sessionCookie") && !has("bearerToken") {
            security.push(json!({ "bearerToken": [] }));
        }
    }
}

/// Document what the router does around every operation: 406 where a body is negotiated, and `HEAD`/`OPTIONS`
/// on the path item (as text: separate operations would double the document and every generated client).
fn describe_negotiation(item: &mut Value, allow: Option<String>) {
    for method in METHODS {
        let Some(op) = item.get_mut(method) else { continue };
        if negotiation::success_media_types(op).is_some()
            && let Some(responses) = op.get_mut("responses").and_then(Value::as_object_mut)
        {
            responses.entry("406").or_insert_with(|| crate::doc::problem_response(406));
        }
    }
    if let (Some(allow), None) = (allow, item.get("description")) {
        let head = if item.get("get").is_some() && item.get("head").is_none() {
            " `HEAD` answers like `GET`, without a body."
        } else {
            ""
        };
        item["description"] =
            json!(format!("`OPTIONS` answers 204 with `Allow: {allow}`, without authentication.{head}"));
    }
}

/// `{ui_path}` (embedded Swagger UI) and `{spec_path}` (the document, behind the access policy).
fn docs_router<S: Clone + Send + Sync + 'static>(
    config: &RestConfig,
    doc: Arc<OpenApi>,
    services: RestServices,
) -> Router<S> {
    let policy: Arc<dyn Permission> = match config.docs.access {
        DocsAccess::Public => Arc::new(crate::permission::AllowAny),
        DocsAccess::Authenticated => Arc::new(IsAuthenticated),
        DocsAccess::Admin => Arc::new(All(vec![Box::new(IsAuthenticated), Box::new(IsAdmin)])),
    };
    let spec: Router<S> = Router::new()
        .route(
            &config.docs.spec_path,
            get(move |caller: Caller| {
                let doc = doc.clone();
                let policy = policy.clone();
                async move {
                    caller.require(policy.as_ref(), "openapi", Operation::Retrieve)?;
                    Ok::<_, RestError>(axum::Json((*doc).clone()))
                }
            }),
        )
        .layer(Extension(services));
    let ui: Router<S> = SwaggerUi::new(config.docs.ui_path.clone())
        .config(Config::new([config.docs.spec_path.clone()]).persist_authorization(false))
        .into();
    ui.layer(axum::middleware::from_fn(docs_csp)).merge(spec)
}

/// Swagger UI styles itself inline, so only its subtree allows `style-src 'unsafe-inline'`.
async fn docs_csp(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    res.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; \
             object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
        ),
    );
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slash_modes() {
        assert_eq!(apply_slash("/posts/", TrailingSlash::Never), "/posts");
        assert_eq!(apply_slash("/posts", TrailingSlash::Always), "/posts/");
        assert_eq!(apply_slash("/", TrailingSlash::Never), "/");
    }

    #[test]
    fn base_path_validation() {
        let ok = RestConfig::default();
        assert_eq!(ok.base_path().unwrap(), "/api/v1");
        for bad in ["", "/", "api", "/api/", "/a//b", "/{x}"] {
            assert!(RestConfig { prefix: bad.into(), ..Default::default() }.base_path().is_err(), "{bad}");
        }
        assert!(RestConfig { version: Some("v 1".into()), ..Default::default() }.base_path().is_err());
        assert_eq!(RestConfig { version: None, ..Default::default() }.base_path().unwrap(), "/api");
    }
}
