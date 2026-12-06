use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use caravel_core::ModelAdapter;
use caravel_http::{RateLimiter, apply_base_layers};
use sea_orm::DatabaseConnection;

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

pub(crate) struct Inner {
    pub db: DatabaseConnection,
    pub models: Vec<Arc<dyn ModelAdapter>>,
    pub config: AdminConfig,
    pub ip_limiter: RateLimiter,
    pub user_limiter: RateLimiter,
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

    /// Router serving `/admin/api/*` and the embedded UI under `/admin/`.
    /// Wrapped in the framework's base layers (tracing, limits, security headers).
    pub fn router(self) -> Router {
        let c = &self.config;
        let state: AdminState = Arc::new(Inner {
            ip_limiter: RateLimiter::new(c.login_attempts_per_ip, c.login_window),
            user_limiter: RateLimiter::new(c.login_attempts_per_user, c.login_window),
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
        apply_base_layers(router)
    }
}
