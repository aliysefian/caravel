//! Example application: a blog whose `Post` model is managed through the admin.
//!
//! Everything a Caravel project owns is visible here: the model, the explicit
//! migrations, the admin registration, and the router.

pub mod jobs;
pub mod migrator;
pub mod note;
pub mod post;
pub mod rest;

use axum::Router;
use axum::extract::State;
use axum::response::{Json, Redirect};
use axum::routing::get;
use caravel_admin::{AdminConfig, AdminSite};
use caravel_cli::{DeclaredSchedule, TaskError, WorkerRuntime};
use caravel_orm::SeaAdapter;
use caravel_rest::{DocsAccess, DocsConfig, RestConfig};
use caravel_tasks::apalis::layers::retry::RetryPolicy;
use caravel_tasks::apalis::prelude::*;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

/// The admin site with exactly the models this application chooses to expose.
///
/// Notes carry a row-level policy (ADR-0020): every row-touching adapter call
/// is filtered to the caller's own notes; superusers bypass the policy.
pub fn admin_site(db: DatabaseConnection, config: AdminConfig) -> AdminSite {
    AdminSite::new(db.clone(), config)
        .register(SeaAdapter::<post::Model>::new(db.clone()))
        .expect("slugs are unique")
        .register(SeaAdapter::<note::Model>::new(db).with_row_policy(note::NoteOwnerPolicy))
        .expect("slugs are unique")
}

/// Documentation policy from `BLOG_API_DOCS`: `off`, `public`, `authenticated` (default) or `admin`.
fn docs_config() -> DocsConfig {
    docs_config_for(std::env::var("BLOG_API_DOCS").ok().as_deref())
}

pub fn docs_config_for(mode: Option<&str>) -> DocsConfig {
    let access = match mode {
        Some("off") => return DocsConfig::disabled(),
        Some("public") => DocsAccess::Public,
        Some("admin") => DocsAccess::Admin,
        _ => DocsAccess::Authenticated,
    };
    DocsConfig { access, ..DocsConfig::default() }
}

/// The REST API (`/api/v1/posts`, OpenAPI at `/openapi.json`, Swagger UI at `/docs`).
///
/// It authenticates with the admin's sessions and checks the admin's per-model grants, which is why the
/// admin's session cookie is widened from `/admin` to `/` (see `docs/rest-framework.md`).
pub fn rest_api(site: &AdminSite) -> caravel_rest::RestApi<DatabaseConnection> {
    let config = RestConfig { title: "Blog API".into(), docs: docs_config(), ..RestConfig::default() };
    rest::urls::router(site.database())
        .build(&config, std::sync::Arc::new(site.authenticator()), std::sync::Arc::new(site.audit_sink()))
        .unwrap_or_else(|errors| panic!("invalid REST configuration: {errors:?}"))
}

pub fn router(db: DatabaseConnection, mut config: AdminConfig) -> Router {
    config.session_cookie_path = "/".into();
    // The admin router carries the framework's base layers (tracing, limits,
    // security headers); the application's own routes must opt in explicitly.
    let public = caravel_http::apply_base_layers(
        Router::new()
            .route("/", get(|| async { Redirect::temporary("/admin/") }))
            .route("/api/posts", get(published_posts))
            .with_state(db.clone()),
    );
    // The jobs dashboard (ADR-0023) lives under /admin/api/jobs, behind the admin's session auth.
    let jobs = caravel_tasks::jobs::router(&config, <Blog as caravel_cli::Project>::schedules());
    let site = admin_site(db, config);
    let rest = rest_api(&site).router.with_state(site.database());
    site.merge_api(jobs).merge(public).merge(rest)
}

/// Public, unauthenticated read-only endpoint: the 25 newest published posts.
async fn published_posts(
    State(db): State<DatabaseConnection>,
) -> Result<Json<Vec<post::Model>>, axum::http::StatusCode> {
    post::Entity::find()
        .filter(post::Column::Published.eq(true))
        .order_by_desc(post::Column::Id)
        .limit(25)
        .all(&db)
        .await
        .map(Json)
        .map_err(|e| {
            eprintln!("published_posts: {e}");
            axum::http::StatusCode::INTERNAL_SERVER_ERROR
        })
}

pub struct Blog;

impl caravel_cli::Project for Blog {
    type Migrator = migrator::Migrator;

    fn admin_site(db: DatabaseConnection, config: AdminConfig) -> AdminSite {
        admin_site(db, config)
    }

    fn router(db: DatabaseConnection, config: AdminConfig) -> Router {
        router(db, config)
    }

    /// `blog openapi export`: built from the same registrations as the running API, with no database.
    fn openapi() -> Option<caravel_cli::serde_json::Value> {
        let site = admin_site(DatabaseConnection::default(), AdminConfig::default());
        Some(caravel_cli::serde_json::to_value(&*rest_api(&site).openapi).expect("document serializes"))
    }

    /// This application's cron schedules (ADR-0023): a nightly post digest at 03:00 UTC.
    fn schedules() -> Vec<DeclaredSchedule> {
        vec![DeclaredSchedule::job(
            "post-digest",
            "0 3 * * *",
            jobs::PostDigest { requested_by: "cron".into() },
        )]
    }

    /// The built-in maintenance jobs, this application's cron schedules, and its own `PostDigest` worker.
    async fn run_workers(rt: WorkerRuntime) -> Result<(), TaskError> {
        let digest = WorkerBuilder::new(format!("blog-post-digest-{}", std::process::id()))
            .backend(rt.ctx.queue::<jobs::PostDigest>().await?)
            .data(rt.ctx.db.clone())
            .retry(RetryPolicy::retries(3))
            .build(jobs::post_digest);
        let stop = rt.shutdown.clone();
        let digest = async move {
            let signal = async {
                caravel_tasks::wait_for_shutdown(stop).await;
                Ok::<(), std::io::Error>(())
            };
            digest.run_until(signal).await.map_err(|e| TaskError::Worker(e.to_string()))
        };
        tokio::try_join!(rt.run_maintenance(), rt.run_schedules(), digest)?;
        Ok(())
    }
}
