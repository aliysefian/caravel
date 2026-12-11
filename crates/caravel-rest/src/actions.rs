//! Custom ViewSet actions (`POST /posts/{id}/publish`, `GET /posts/stats`, ...).
//!
//! An action goes through the same pipeline as the CRUD operations: authentication (and CSRF), the resource's
//! permission policy for [`Operation::Custom`], query scoping and object-level permission for detail actions,
//! `If-Match` for state-changing detail actions, request validation, audit, Problem Details errors, and an
//! OpenAPI operation generated from the same registration.

use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use axum::Extension;
use axum::Json;
use axum::extract::{Path, Request};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, on};
use caravel_core::{JsonMap, etag};
use caravel_orm::AdminModel;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use utoipa::ToSchema;
use utoipa::openapi::HttpMethod;
use utoipa_axum::router::UtoipaMethodRouter;

use crate::RestError;
use crate::context::{Caller, RestServices, audit, parse_dto, quote_etag, read_json};
use crate::doc::{OpDoc, if_match_param, path_param, security};
use crate::permission::{Grant, Operation};
use crate::router::BuildError;
use crate::schema::Schemas;
use crate::validate::Validate;
use crate::viewset::{Handle, ModelResource, endpoint};

/// Where the action lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// `/{resource}/{id}/{name}`: runs on one object (scoped, object-permission-checked, `If-Match` honoured).
    Detail,
    /// `/{resource}/{name}`.
    Collection,
}

/// Declarative part of an action.
#[derive(Debug, Clone)]
pub struct ActionSpec {
    name: &'static str,
    scope: Scope,
    method: Method,
    grant: Grant,
    summary: Option<String>,
    description: Option<String>,
    status: StatusCode,
}

impl ActionSpec {
    /// `grant` is the model grant required by the default policy (e.g. `Grant::Change` for "publish").
    /// `GET` actions are *safe* and must not change state; every other method is treated as a write.
    pub fn detail(name: &'static str, method: Method, grant: Grant) -> Self {
        Self::new(name, Scope::Detail, method, grant)
    }

    pub fn collection(name: &'static str, method: Method, grant: Grant) -> Self {
        Self::new(name, Scope::Collection, method, grant)
    }

    fn new(name: &'static str, scope: Scope, method: Method, grant: Grant) -> Self {
        Self { name, scope, method, grant, summary: None, description: None, status: StatusCode::OK }
    }

    pub fn summary(mut self, s: impl Into<String>) -> Self {
        self.summary = Some(s.into());
        self
    }

    pub fn description(mut self, s: impl Into<String>) -> Self {
        self.description = Some(s.into());
        self
    }

    /// Success status (default 200).
    pub fn status(mut self, s: StatusCode) -> Self {
        self.status = s;
        self
    }

    fn safe(&self) -> bool {
        matches!(self.method, Method::GET | Method::HEAD)
    }

    pub fn operation(&self) -> Operation {
        Operation::Custom { name: self.name, grant: self.grant, safe: self.safe() }
    }
}

/// How an action reads its request body.
#[async_trait]
pub trait ActionInput: Sized + Send + 'static {
    async fn read(req: Request) -> Result<Self, RestError>;
    /// Register the body schema; `None` = the action takes no body.
    fn schema(schemas: &mut Schemas) -> Option<Value>;
}

/// The action takes no request body.
pub struct NoInput;

#[async_trait]
impl ActionInput for NoInput {
    async fn read(_: Request) -> Result<Self, RestError> {
        Ok(NoInput)
    }
    fn schema(_: &mut Schemas) -> Option<Value> {
        None
    }
}

/// A validated JSON body of type `B` (same rules as [`crate::Body`]).
pub struct Input<B>(pub B);

#[async_trait]
impl<B: DeserializeOwned + Validate + ToSchema + Send + 'static> ActionInput for Input<B> {
    async fn read(req: Request) -> Result<Self, RestError> {
        parse_dto::<B>(read_json(req).await?).map(Input)
    }
    fn schema(schemas: &mut Schemas) -> Option<Value> {
        Some(schemas.add::<B>())
    }
}

/// What an action returns.
pub trait ActionOutput: Send + 'static {
    fn into_response(self, status: StatusCode) -> Response;
    /// Register the response schema; `None` = no content.
    fn schema(schemas: &mut Schemas) -> Option<Value>;
}

/// A JSON response body, optionally with an `ETag` for the object it describes.
pub struct Reply<T>(pub T, pub Option<String>);

impl<T> Reply<T> {
    pub fn new(body: T) -> Self {
        Reply(body, None)
    }

    /// Attach the `ETag` of `record` (`Model::to_record()`), so clients can follow up with `If-Match`.
    pub fn with_etag(mut self, record: &JsonMap) -> Self {
        self.1 = Some(quote_etag(&etag(record)));
        self
    }
}

impl<T: Serialize + ToSchema + Send + 'static> ActionOutput for Reply<T> {
    fn into_response(self, status: StatusCode) -> Response {
        let mut res = (status, Json(self.0)).into_response();
        if let Some(v) = self.1.and_then(|t| HeaderValue::from_str(&t).ok()) {
            res.headers_mut().insert(header::ETAG, v);
        }
        res
    }
    fn schema(schemas: &mut Schemas) -> Option<Value> {
        Some(schemas.add::<T>())
    }
}

/// An empty response (use with [`ActionSpec::status`]`(204)`).
pub struct NoContent;

impl ActionOutput for NoContent {
    fn into_response(self, status: StatusCode) -> Response {
        status.into_response()
    }
    fn schema(_: &mut Schemas) -> Option<Value> {
        None
    }
}

/// Everything an action handler gets. By the time it runs, the caller is authenticated and authorized, the
/// object (detail actions) is loaded through the query scope and object-permission-checked, `If-Match` has
/// been verified, and the body is parsed and validated.
pub struct ActionCall<R: ModelResource, I> {
    pub handle: Arc<Handle<R>>,
    pub caller: Caller,
    pub services: RestServices,
    /// `Some` for detail actions.
    pub object: Option<R::Model>,
    pub input: I,
    name: &'static str,
    conditional: bool,
}

impl<R: ModelResource, I> ActionCall<R, I> {
    /// Persist a change to the loaded object: conditional on its unchanged state (atomic), with the
    /// resource's `before_update` hook and an audit entry `action:{name}`. Panics only if called from a
    /// collection action (no object), which is a programming error.
    pub async fn save(&self, mutate: impl FnOnce(&R, &mut R::Active) + Send) -> Result<R::Model, RestError> {
        let object = self.object.as_ref().expect("ActionCall::save needs a detail action");
        self.handle
            .save(
                &self.caller,
                &self.services,
                &format!("action:{}", self.name),
                object,
                self.conditional,
                mutate,
            )
            .await
    }

    /// Audit something the action did on its own.
    pub async fn audit(&self, detail: Option<Value>) {
        let id = self.object.as_ref().and_then(|o| crate::viewset::pk_of(self.handle.meta, &o.to_record()));
        audit(&self.services, &self.caller, &format!("action:{}", self.name), self.handle.slug, id, detail)
            .await;
    }
}

type Builder<R> = Box<dyn FnOnce(&Arc<Handle<R>>) -> Result<UtoipaMethodRouter<()>, BuildError> + Send>;

/// A custom action ready to be registered with [`crate::ViewSet::action`].
pub struct ActionRoute<R: ModelResource> {
    build: Builder<R>,
}

impl<R: ModelResource> ActionRoute<R> {
    pub fn new<I, O, F, Fut>(spec: ActionSpec, handler: F) -> Self
    where
        I: ActionInput,
        O: ActionOutput,
        F: Fn(ActionCall<R, I>) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Result<O, RestError>> + Send + 'static,
    {
        let build: Builder<R> = Box::new(move |h| register::<R, I, O, F, Fut>(h, spec, handler));
        Self { build }
    }

    pub(crate) fn into_endpoint(self, h: &Arc<Handle<R>>) -> Result<UtoipaMethodRouter<()>, BuildError> {
        (self.build)(h)
    }
}

fn http_method(m: &Method) -> Option<(HttpMethod, MethodFilter)> {
    Some(match *m {
        Method::GET => (HttpMethod::Get, MethodFilter::GET),
        Method::POST => (HttpMethod::Post, MethodFilter::POST),
        Method::PUT => (HttpMethod::Put, MethodFilter::PUT),
        Method::PATCH => (HttpMethod::Patch, MethodFilter::PATCH),
        Method::DELETE => (HttpMethod::Delete, MethodFilter::DELETE),
        _ => return None,
    })
}

fn register<R, I, O, F, Fut>(
    h: &Arc<Handle<R>>,
    spec: ActionSpec,
    handler: F,
) -> Result<UtoipaMethodRouter<()>, BuildError>
where
    R: ModelResource,
    I: ActionInput,
    O: ActionOutput,
    F: Fn(ActionCall<R, I>) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Result<O, RestError>> + Send + 'static,
{
    let slug = h.slug;
    let bad = |m: &str| BuildError::Invalid(format!("action '{slug}.{}': {m}", spec.name));
    let (doc_method, filter) =
        http_method(&spec.method).ok_or_else(|| bad("method must be GET, POST, PUT, PATCH or DELETE"))?;
    if !spec.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') || spec.name.is_empty() {
        return Err(bad("name may contain only letters, digits, '-' and '_'"));
    }
    if spec.safe() && spec.grant != Grant::View {
        return Err(bad("a safe (GET) action may only require the `view` grant"));
    }
    if spec.status == StatusCode::NO_CONTENT && O::schema(&mut Schemas::new()).is_some() {
        return Err(bad("204 cannot carry a body"));
    }
    let op = spec.operation();
    let detail = spec.scope == Scope::Detail;
    let path =
        if detail { format!("/{slug}/{{id}}/{}", spec.name) } else { format!("/{slug}/{}", spec.name) };

    let mut schemas = Schemas::new();
    let body = I::schema(&mut schemas);
    let ok_schema = O::schema(&mut schemas);
    let mut params = vec![];
    if detail {
        params.push(path_param(
            "id",
            match h.meta.primary_key().kind {
                caravel_core::FieldKind::Integer => serde_json::json!({"type": "integer", "format": "int64"}),
                caravel_core::FieldKind::Uuid => serde_json::json!({"type": "string", "format": "uuid"}),
                _ => serde_json::json!({"type": "string"}),
            },
        ));
        if !op.is_safe() {
            params.push(if_match_param(h.if_match == crate::viewset::IfMatch::Required));
        }
    }
    let mut problems = vec![401, 403];
    if detail {
        problems.push(404);
        if !op.is_safe() {
            problems.extend([412, 428]);
        }
    }
    if body.is_some() {
        problems.extend([400, 413, 415, 422]);
    }
    let policy = h.resource.permission(op);
    let doc = OpDoc {
        tag: slug.into(),
        id: format!("{slug}_{}", spec.name.replace('-', "_")),
        summary: spec.summary.clone().unwrap_or_else(|| format!("{} ({})", spec.name, h.meta.verbose_name)),
        description: format!(
            "{} Access: {}.",
            spec.description.clone().unwrap_or_default(),
            policy.describe()
        )
        .trim()
        .to_owned(),
        params,
        body,
        ok_status: spec.status.as_u16(),
        ok_description: "Success.".into(),
        ok_schema,
        ok_headers: None,
        not_modified: false,
        problems,
        security: security(policy, slug, op),
    };
    let operation = doc.build().map_err(|m| bad(&m))?;

    let state = (h.clone(), handler, spec);
    let router = if detail {
        let s = state;
        on(
            filter,
            move |Extension(services): Extension<RestServices>,
                  caller: Caller,
                  Path(id): Path<String>,
                  req: Request| {
                let (h, f, spec) = s.clone();
                async move { run::<R, I, O, F, Fut>(h, f, spec, services, caller, Some(id), req).await }
            },
        )
    } else {
        let s = state;
        on(filter, move |Extension(services): Extension<RestServices>, caller: Caller, req: Request| {
            let (h, f, spec) = s.clone();
            async move { run::<R, I, O, F, Fut>(h, f, spec, services, caller, None, req).await }
        })
    };
    Ok(endpoint(&path, doc_method, operation, schemas, router))
}

async fn run<R, I, O, F, Fut>(
    h: Arc<Handle<R>>,
    f: F,
    spec: ActionSpec,
    services: RestServices,
    caller: Caller,
    id: Option<String>,
    req: Request,
) -> Result<Response, RestError>
where
    R: ModelResource,
    I: ActionInput,
    O: ActionOutput,
    F: Fn(ActionCall<R, I>) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Result<O, RestError>> + Send + 'static,
{
    let op = spec.operation();
    h.authorize(&caller, op)?;
    let object = match &id {
        Some(id) => Some(h.load(&caller, op, id).await?),
        None => None,
    };
    let conditional = match &object {
        Some(o) if !op.is_safe() => h.precondition(req.headers(), o)?.is_some(),
        _ => false,
    };
    let input = I::read(req).await?;
    let out =
        f(ActionCall { handle: h, caller, services, object, input, name: spec.name, conditional }).await?;
    Ok(out.into_response(spec.status))
}
