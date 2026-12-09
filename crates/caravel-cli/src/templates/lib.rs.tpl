pub mod migrator;
pub mod note;
// `caravel startapp` prints what replaces the next comment line.
// startapp:mod

use axum::Router;
use caravel_admin::{AdminConfig, AdminSite};
use caravel_orm::SeaAdapter;
use caravel_rest::{DocsConfig, RestApi, RestConfig, RestRouter};
use sea_orm::DatabaseConnection;

pub struct App;

/// REST routes of every app.
#[allow(unused_variables)]
pub fn rest_router(db: DatabaseConnection) -> RestRouter {
    RestRouter::new()
    // `caravel startapp` prints what replaces the next comment line.
    // startapp:rest
}

/// The REST API: `/api/v1/...`, OpenAPI at `/openapi.json`, Swagger UI at `/docs` (sign in to the admin
/// first; the document is closed to anonymous callers). Swap `DocsConfig` to change that or to disable it.
pub fn rest_api(site: &AdminSite) -> RestApi {
    let config = RestConfig { title: "{{name}} API".into(), docs: DocsConfig::default(), ..RestConfig::default() };
    rest_router(site.database())
        .build(&config, std::sync::Arc::new(site.authenticator()), std::sync::Arc::new(site.audit_sink()))
        .unwrap_or_else(|errors| panic!("invalid REST configuration: {errors:?}"))
}

pub fn admin_site(db: DatabaseConnection, config: AdminConfig) -> AdminSite {
    let site = AdminSite::new(db.clone(), config);
    // Only models registered here appear in the admin.
    let site = site.register(SeaAdapter::<note::Model>::new(db.clone())).expect("unique slugs");
    // `caravel startapp` prints what replaces the next comment line.
    // startapp:admin
    site
}

impl caravel_cli::Project for App {
    type Migrator = migrator::Migrator;

    fn admin_site(db: DatabaseConnection, config: AdminConfig) -> AdminSite {
        admin_site(db, config)
    }

    fn router(db: DatabaseConnection, mut config: AdminConfig) -> Router {
        // The REST API accepts the admin's session, so the session cookie must reach `/api`, not only `/admin`.
        config.session_cookie_path = "/".into();
        let site = admin_site(db, config);
        let rest = rest_api(&site).router;
        site.router().merge(rest)
    }

    fn openapi() -> Option<caravel_cli::serde_json::Value> {
        let site = admin_site(DatabaseConnection::default(), AdminConfig::default());
        Some(caravel_cli::serde_json::to_value(&*rest_api(&site).openapi).expect("document serializes"))
    }
}
