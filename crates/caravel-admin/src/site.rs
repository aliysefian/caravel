use std::sync::Arc;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::get;
use caravel_core::{ModelAdapter, ModelMeta};
use caravel_http::media::Storage;
use caravel_http::{RateLimit, RateLimiter, RedisRateLimiter, apply_base_layers_with_uploads};
use sea_orm::DatabaseConnection;
use utoipa_swagger_ui::{Config, SwaggerUi};

use crate::session::{AdminAuditSink, CompositeAuthenticator, SessionAuthenticator};
use crate::tokens::BearerAuthenticator;
use crate::{AccountsError, AdminAccounts, AdminConfig, api, assets};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RegisterError {
    #[error("a model with slug '{0}' is already registered")]
    DuplicateSlug(&'static str),
    #[error("model '{0}' has file fields: call `AdminSite::with_media` before registering it")]
    NoMediaStorage(&'static str),
}

/// The explicit, application-owned model registry.
///
/// There is no global state: build a site, register models, mount the router.
///
/// ```
/// # mod post {
/// #     use caravel_orm::sea_orm::entity::prelude::*;
/// #     #[derive(Clone, Debug, PartialEq, DeriveEntityModel, caravel_orm::AdminModel)]
/// #     #[sea_orm(table_name = "posts")]
/// #     #[admin(name = "Post", slug = "posts")]
/// #     pub struct Model { #[sea_orm(primary_key)] pub id: i32, #[admin(max_length = 200)] pub title: String }
/// #     #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)] pub enum Relation {}
/// #     impl ActiveModelBehavior for ActiveModel {}
/// # }
/// # use caravel_admin::{AdminConfig, AdminSite, RegisterError};
/// # use caravel_orm::SeaAdapter;
/// # fn router(db: caravel_orm::sea_orm::DatabaseConnection) -> Result<axum::Router, RegisterError> {
/// let site = AdminSite::new(db.clone(), AdminConfig::default())
///     .register(SeaAdapter::<post::Model>::new(db.clone()))?;
/// let app = site.router();
/// # Ok(app) }
/// ```
pub struct AdminSite {
    db: DatabaseConnection,
    models: Vec<Arc<dyn ModelAdapter>>,
    config: AdminConfig,
    media: Option<Arc<dyn Storage>>,
    limits: Limits,
}

/// One budget each for the admin and the public sign-in pages together ([`AdminSite::accounts`]).
#[derive(Clone)]
struct Limits {
    ip: Arc<dyn RateLimit>,
    user: Arc<dyn RateLimit>,
    token: Arc<dyn RateLimit>,
    reset: Arc<dyn RateLimit>,
}

impl Limits {
    fn new(c: &AdminConfig) -> Self {
        Self {
            ip: limiter(c, "login:ip", c.login_attempts_per_ip),
            user: limiter(c, "login:user", c.login_attempts_per_user),
            token: limiter(c, "token", c.login_attempts_per_ip),
            reset: limiter(c, "reset", c.login_attempts_per_ip),
        }
    }
}

/// Read-only model information used by project tooling such as `makemigrations`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredModel {
    pub meta: &'static ModelMeta,
    pub table: String,
}

/// Shared handler state for the admin API: the database, the model registry, the
/// configuration, and the login rate limiters. Handed to API routers mounted with
/// [`AdminSite::merge_api`] (for example `caravel_tasks::jobs::router`), which
/// extract it as axum's `State<AdminState>`.
pub struct Inner {
    pub db: DatabaseConnection,
    pub models: Vec<Arc<dyn ModelAdapter>>,
    pub config: AdminConfig,
    pub ip_limiter: Arc<dyn RateLimit>,
    pub user_limiter: Arc<dyn RateLimit>,
    /// Issuance budget for `POST /admin/api/tokens`, per client address.
    pub token_limiter: Arc<dyn RateLimit>,
    /// Budget for the password-reset endpoints (`POST /admin/api/password-resets`
    /// issuance and `POST /admin/api/reset-password` exchange), per client address.
    pub reset_limiter: Arc<dyn RateLimit>,
    /// Where the files of file and image fields are kept ([`AdminSite::with_media`]).
    pub media: Option<Arc<dyn Storage>>,
}

/// The admin's shared state: [`Inner`] behind an `Arc`.
pub type AdminState = Arc<Inner>;

impl AdminSite {
    pub fn new(db: DatabaseConnection, config: AdminConfig) -> Self {
        let limits = Limits::new(&config);
        Self { db, models: vec![], config, media: None, limits }
    }

    /// Where uploaded files are kept, for models with `#[admin(file)]` or `#[admin(image)]` fields. Give the REST
    /// API the same storage.
    pub fn with_media(mut self, storage: Arc<dyn Storage>) -> Self {
        self.media = Some(storage);
        self
    }

    /// Expose a model in the admin. Registration order is navigation order.
    pub fn register<A: ModelAdapter + 'static>(mut self, adapter: A) -> Result<Self, RegisterError> {
        let slug = adapter.meta().slug;
        if self.models.iter().any(|m| m.meta().slug == slug) {
            return Err(RegisterError::DuplicateSlug(slug));
        }
        if self.media.is_none() && adapter.meta().fields.iter().any(|f| f.kind.is_file()) {
            return Err(RegisterError::NoMediaStorage(slug));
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

    /// Session **or** bearer-token authentication for API crates that must
    /// accept the admin's accounts and sessions (`caravel-rest` takes it through
    /// the `caravel_http::Authenticator` trait; it never depends on this
    /// crate). A request carrying both a session cookie and an `Authorization`
    /// header is rejected rather than guessed (ADR-0021); the bearer half
    /// ([`BearerAuthenticator`](crate::tokens::BearerAuthenticator)) and the
    /// token table live in `caravel-auth`, the cookie/CSRF half here.
    pub fn authenticator(&self) -> CompositeAuthenticator {
        let session = SessionAuthenticator { db: self.db.clone(), config: self.config.clone() };
        let bearer = BearerAuthenticator::new(
            self.db.clone(),
            limiter(&self.config, "token", self.config.login_attempts_per_ip),
            Arc::new(AdminAuditSink { db: self.db.clone() }),
        );
        CompositeAuthenticator::new(session, bearer)
    }

    /// The admin's accounts for public sign-in pages (`caravel_web::AccountPages`): the same sessions, the same limits
    /// and the same audit log as the admin's own login. Fails unless
    /// [`session_cookie_path`](AdminConfig::session_cookie_path) is `/`, because the pages would not see the session.
    pub fn accounts(&self) -> Result<AdminAccounts, AccountsError> {
        AdminAccounts::new(self.state())
    }

    fn state(&self) -> AdminState {
        let limits = self.limits.clone();
        Arc::new(Inner {
            ip_limiter: limits.ip,
            user_limiter: limits.user,
            token_limiter: limits.token,
            reset_limiter: limits.reset,
            media: self.media.clone(),
            db: self.db.clone(),
            models: self.models.clone(),
            config: self.config.clone(),
        })
    }

    /// Audit sink writing to the admin's audit log.
    pub fn audit_sink(&self) -> AdminAuditSink {
        AdminAuditSink { db: self.db.clone() }
    }

    /// Router serving `/admin/api/*` and the embedded UI under `/admin/`.
    /// Wrapped in the framework's base layers (tracing, limits, security headers).
    pub fn router(self) -> Router {
        self.merge_api(Router::<AdminState>::new())
    }

    /// Like [`AdminSite::router`], but merges `extra` — an API router sharing the
    /// admin's state type — into the same top-level tree before the state is applied.
    /// The merged routes get the admin's session/CSRF authentication (through the
    /// [`Authed`](crate::Authed) extractor), its base layers, and its ETag conventions.
    ///
    /// Use this to mount additional API trees under the admin's protection, e.g. the
    /// jobs dashboard: `site.merge_api(caravel_tasks::jobs::router(&config, schedules))`.
    pub fn merge_api(self, extra: Router<AdminState>) -> Router {
        let state = self.state();
        let router = Router::new()
            .nest("/admin/api", api::router())
            .route("/admin", get(assets::redirect_to_slash))
            .route("/admin/", get(assets::index))
            .route("/admin/{*path}", get(assets::asset))
            .merge(extra)
            .with_state(state);

        // Swagger UI (assets are vendored in the binary). It only serves static files; the OpenAPI
        // document it loads is `/admin/api/openapi.json`, which needs a session. Swagger UI styles
        // itself with inline CSS, so this one subtree gets a slightly looser CSP than the rest.
        let docs: Router = SwaggerUi::new("/admin/api/docs")
            .config(Config::new(["/admin/api/openapi.json"]).persist_authorization(false))
            .into();
        let docs = docs.layer(axum::middleware::from_fn(docs_csp));

        apply_base_layers_with_uploads(router.merge(docs), crate::files::upload_routes())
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
