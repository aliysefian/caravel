//! A small application: a stand-in authenticator, one page and one form.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::{FromRef, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use caravel_core::ValidationErrors;
use caravel_http::{ApiError, Authenticator, Principal, apply_base_layers};
use caravel_web::{
    Form, FormData, FormField, FormView, FromForm, PageError, Templates, Visitor, Web, see_other,
};
use http_body_util::BodyExt;
use tower::ServiceExt;

pub const SECRET: &str = "s3cret-value";

/// `Cookie: user=<name>` signs in as `<name>` with the CSRF token `token-of-<name>`; `user=expired` is a dead session.
pub struct Cookies;

#[async_trait::async_trait]
impl Authenticator for Cookies {
    async fn authenticate(&self, parts: &Parts) -> Result<Option<Principal>, ApiError> {
        if parts.headers.contains_key(header::AUTHORIZATION) {
            return Err(ApiError::Unauthorized);
        }
        let Some(cookie) = parts.headers.get(header::COOKIE).and_then(|c| c.to_str().ok()) else {
            return Ok(None);
        };
        let user = cookie.strip_prefix("user=").unwrap();
        if user == "expired" {
            return Err(ApiError::Unauthorized);
        }
        let token = format!("token-of-{user}");
        if parts.method == Method::POST
            && parts.headers.get("x-csrf-token").and_then(|t| t.to_str().ok()) != Some(&token)
        {
            return Err(ApiError::Forbidden("CSRF token missing or invalid."));
        }
        Ok(Some(Principal::new(1, user, false, []).with_csrf_token(token)))
    }
}

pub fn web(templates: Templates) -> Web {
    Web::new(templates, Arc::new(Cookies), vec!["https://www.example.com".into()])
}

pub struct Res {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

pub async fn send(app: &Router, req: Request<Body>) -> Res {
    let (parts, body) = app.clone().oneshot(req).await.unwrap().into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    Res { status: parts.status, headers: parts.headers, body: String::from_utf8(bytes.to_vec()).unwrap() }
}

pub fn request(method: &str, uri: &str, headers: &[(&str, &str)], body: impl Into<Body>) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(uri).header("host", "localhost:8000");
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    b.body(body.into()).unwrap()
}

/// One page with `value` in its context, rendered from `source`.
pub async fn render(source: &'static str, headers: &[(&str, &str)]) -> Res {
    async fn page(visitor: Visitor) -> impl IntoResponse {
        visitor.page("p.html").with("value", SECRET).with("hostile", "<b x='y' z=\"&\">")
    }
    let templates = Templates::from_sources([("p.html", source)]).unwrap();
    let app = apply_base_layers(Router::new().route("/", get(page)).with_state(web(templates)));
    send(&app, request("GET", "/", headers, "")).await
}

pub struct SignUp {
    pub name: String,
}

impl FromForm for SignUp {
    const FIELDS: &'static [FormField] =
        &[FormField::new("name"), FormField::secret("password"), FormField::new("newsletter")];

    fn from_form(data: &FormData) -> Result<Self, ValidationErrors> {
        assert!(!format!("{data:?}").contains(SECRET), "{data:?}");
        let mut errors = ValidationErrors::new();
        let name = data.required("name", &mut errors).to_owned();
        if data.required("password", &mut errors).len() < 8 {
            errors.add("password", "Too short.");
        }
        if data.get("newsletter").is_some_and(|v| v != "on") {
            errors.add(ValidationErrors::NON_FIELD, "Odd newsletter.");
        }
        errors.into_result().map(|()| Self { name })
    }
}

pub const FORM: &str = "{{ csrf_input }}<input name=\"name\" value=\"{{ form.fields.name.value }}\">\
    <input name=\"password\" value=\"{{ form.fields.password.value }}\">\
    [{{ form.fields.name.errors|join(',') }}][{{ form.fields.password.errors|join(',') }}]\
    [{{ form.errors|join(',') }}]";

#[derive(Clone)]
pub struct App {
    pub web: Web,
    /// `(caller, name)` of every accepted form.
    pub saved: Arc<Mutex<Vec<(String, String)>>>,
}

impl FromRef<App> for Web {
    fn from_ref(app: &App) -> Web {
        app.web.clone()
    }
}

pub async fn sign_up(State(app): State<App>, form: Form<SignUp>) -> Result<Response, PageError> {
    assert!(!format!("{:?}", form.view).contains(SECRET));
    match form.value {
        Ok(s) => {
            let caller = form.visitor.principal().map_or("anonymous", |p| &p.username).to_owned();
            app.saved.lock().unwrap().push((caller, s.name));
            see_other("/welcome")
        }
        Err(errors) => Ok(form
            .visitor
            .page("form.html")
            .status(StatusCode::UNPROCESSABLE_ENTITY)
            .with("form", form.view.with_errors(&errors))
            .into_response()),
    }
}

pub async fn blank(visitor: Visitor) -> impl IntoResponse {
    visitor.page("form.html").with("form", FormView::blank::<SignUp>())
}

pub fn app() -> (Router, App) {
    let templates = Templates::from_sources([("form.html", FORM)]).unwrap();
    let state = App { web: web(templates), saved: Arc::default() };
    // Deliberately without the base layers: the extractor's own limits must hold.
    let router = Router::new()
        .route("/", any(sign_up))
        .route("/blank", get(blank))
        .route("/visitor", any(blank))
        .with_state(state.clone());
    (router, state)
}

pub const URLENCODED: (&str, &str) = ("content-type", "application/x-www-form-urlencoded");
pub const ALICE: (&str, &str) = ("cookie", "user=alice");

pub async fn post(app: &Router, uri: &str, headers: &[(&str, &str)], body: impl Into<Body>) -> Res {
    let mut all = headers.to_vec();
    if !all.iter().any(|(k, _)| *k == "content-type") {
        all.push(URLENCODED);
    }
    send(app, request("POST", uri, &all, body)).await
}
