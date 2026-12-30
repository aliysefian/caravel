pub mod migrator;
pub mod note;
pub mod pages;
pub mod settings;
// `caravel startapp` prints what replaces the next comment line.
// startapp:mod

use std::sync::Arc;

use axum::Router;
use caravel_admin::{AdminConfig, AdminSite};
use caravel_cli::{CliError, Startup};
use caravel_orm::SeaAdapter;
use caravel_rest::{DocsConfig, RestApi, RestConfig, RestRouter};
use caravel_web::Web;
use sea_orm::DatabaseConnection;

use settings::Settings;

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
    let config = RestConfig {
        title: "{{name}} API".into(),
        docs: DocsConfig::default(),
        ..RestConfig::default()
    };
    rest_router(site.database())
        .build(&config, Arc::new(site.authenticator()), Arc::new(site.audit_sink()))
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

/// Everything the server answers: the admin, the REST API, the public pages and their static files.
pub fn router(db: DatabaseConnection, mut config: AdminConfig, settings: &Settings) -> Router {
    // The REST API and the pages accept the admin's session, so its cookie must reach them, not only `/admin`.
    config.session_cookie_path = "/".into();
    let trusted_origins = config.trusted_origins.clone();
    let site = admin_site(db.clone(), config);
    let rest = rest_api(&site).router;
    let files = pages::static_files();
    let web = Web::new(pages::templates(&files), Arc::new(site.authenticator()), trusted_origins);
    let pages = pages::router(db, web, &settings.title, &files);
    site.router().merge(rest).merge(pages)
}

impl caravel_cli::Project for App {
    type Migrator = migrator::Migrator;

    fn admin_site(db: DatabaseConnection, config: AdminConfig) -> AdminSite {
        admin_site(db, config)
    }

    /// Loads the settings once and hands them to the router. A mistake in them stops `runserver` with the reason.
    fn startup() -> Result<Startup, CliError> {
        let settings = Settings::load()?;
        Ok(Startup::of::<Self>().with_router(move |db, config| router(db, config, &settings)))
    }

    fn openapi() -> Option<caravel_cli::serde_json::Value> {
        let site = admin_site(DatabaseConnection::default(), AdminConfig::default());
        Some(caravel_cli::serde_json::to_value(&*rest_api(&site).openapi).expect("document serializes"))
    }
}
