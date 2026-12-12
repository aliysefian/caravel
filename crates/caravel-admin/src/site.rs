use std::sync::Arc;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::get;
use caravel_core::{ModelAdapter, ModelMeta};
use caravel_http::{RateLimit, RateLimiter, RedisRateLimiter, apply_base_layers};
use sea_orm::DatabaseConnection;
use utoipa_swagger_ui::{Config, SwaggerUi};

use crate::session::{AdminAuditSink, SessionAuthenticator};
use crate::{AdminConfig, api, assets};

#[derive(Debug, thiserror::Error)]
pub enum RegisterError {
    #[error("a model with slug '{0}' is already registered")]
    DuplicateSlug(&'static str),
}

/// The explicit, application-owned model registry.
///
/// There is no global state: build a site, register models, mount the router.
///
/// ```ignore
/// let site = AdminSite::new(db.clone(), AdminConfig::default())
///     .register(SeaAdapter::<post::Model>::new(db.clone()))?;
/// let app = site.router();
/// ```
pub struct AdminSite {
    db: DatabaseConnection,
    models: Vec<Arc<dyn ModelAdapter>>,
    config: AdminConfig,
}

/// Read-only model information used by project tooling such as `makemigrations`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredModel {
    pub meta: &'static ModelMeta,
    pub table: String,
}

pub(crate) struct Inner {
    pub db: DatabaseConnection,
    pub models: Vec<Arc<dyn ModelAdapter>>,
    pub config: AdminConfig,
    pub ip_limiter: Arc<dyn RateLimit>,
    pub user_limiter: Arc<dyn RateLimit>,
}

pub(crate) type AdminState = Arc<Inner>;

impl AdminSite {
    pub fn new(db: DatabaseConnection, config: AdminConfig) -> Self {
        Self { db, models: vec![], config }
    }

    /// Expose a model in the admin. Registration order is navigation order.
    pub fn register<A: ModelAdapter + 'static>(mut self, adapter: A) -> Result<Self, RegisterError> {
        let slug = adapter.meta().slug;
        if self.models.iter().any(|m| m.meta().slug == slug) {
            return Err(RegisterError::DuplicateSlug(slug));
        }
        self.models.push(Arc::new(adapter));
        Ok(self)
    }

    /// Slugs of the registered models, in registration order.
    pub fn model_slugs(&self) -> Vec<&'static str> {
        self.models.iter().map(|m| m.meta().slug).collect()
    }

    /// Registered model metadata and physical table names, in registration order.
    pub fn model_definitions(&self) -> Vec<RegisteredModel> {
        self.models
            .iter()
            .map(|model| RegisteredModel { meta: model.meta(), table: model.table_name() })
            .collect()
    }

    /// The database connection the site was built with.
    pub fn database(&self) -> DatabaseConnection {
        self.db.clone()
    }

    /// Session authentication for API crates that must accept the admin's accounts and sessions
    /// (`caravel-rest` takes it through the `caravel_http::Authenticator` trait; it never depends on this crate).
    pub fn authenticator(&self) -> SessionAuthenticator {
        SessionAuthenticator { db: self.db.clone(), config: self.config.clone() }
    }

    /// Audit sink writing to the admin's audit log.
    pub fn audit_sink(&self) -> AdminAuditSink {
        AdminAuditSink { db: self.db.clone() }
    }

    /// Router serving `/admin/api/*` and the embedded UI under `/admin/`.
    /// Wrapped in the framework's base layers (tracing, limits, security headers).
    pub fn router(self) -> Router {
        let c = &self.config;
        let state: AdminState = Arc::new(Inner {
            ip_limiter: limiter(c, "login:ip", c.login_attempts_per_ip),
            user_limiter: limiter(c, "login:user", c.login_attempts_per_user),
            db: self.db,
            models: self.models,
            config: self.config,
        });
        let router = Router::new()
            .nest("/admin/api", api::router())
            .route("/admin", get(assets::redirect_to_slash))
            .route("/admin/", get(assets::index))
            .route("/admin/{*path}", get(assets::asset))
            .with_state(state);

        // Swagger UI (assets are vendored in the binary). It only serves static files; the OpenAPI
        // document it loads is `/admin/api/openapi.json`, which needs a session. Swagger UI styles
        // itself with inline CSS, so this one subtree gets a slightly looser CSP than the rest.
        let docs: Router = SwaggerUi::new("/admin/api/docs")
            .config(Config::new(["/admin/api/openapi.json"]).persist_authorization(false))
            .into();
        let docs = docs.layer(axum::middleware::from_fn(docs_csp));

        apply_base_layers(router.merge(docs))
    }
}

/// CSP for the API docs page only: same as the global policy, except inline styles are allowed
/// (Swagger UI requires them). Scripts stay `'self'`-only.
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

/// Redis-backed when `redis_url` is configured, in-memory otherwise (or when the URL cannot be parsed,
/// which is logged loudly; the CLI validates the URL up front so this only affects library users).
fn limiter(c: &AdminConfig, name: &str, max_attempts: usize) -> Arc<dyn RateLimit> {
    if let Some(url) = &c.redis_url {
        match RedisRateLimiter::new(url, format!("{}:{name}", c.redis_prefix), max_attempts, c.login_window) {
            Ok(l) => return Arc::new(l),
            Err(e) => tracing::error!(error = %e, "invalid redis_url; login rate limits stay per-process"),
        }
    }
    Arc::new(RateLimiter::new(max_attempts, c.login_window))
}
