//! Example application: a blog whose posts are managed through the admin and read on public pages.
//!
//! Everything a Caravel project owns is visible here: the model, the explicit
//! migrations, the admin registration, and the router.

pub mod comment;
pub mod jobs;
pub mod migrator;
pub mod note;
pub mod pages;
pub mod post;
pub mod rest;
pub mod settings;

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::response::Json;
use axum::routing::get;
use caravel_admin::{AdminConfig, AdminSite, PasswordResetMail};
use caravel_cli::{CliError, DeclaredSchedule, Startup, TaskError, WorkerRuntime};
use caravel_http::media::{self, LocalStorage, Storage};
use caravel_http::{RateLimit, RateLimiter, RedisRateLimiter};
use caravel_orm::SeaAdapter;
use caravel_rest::{DocsConfig, RestConfig};
use caravel_tasks::apalis::layers::retry::RetryPolicy;
use caravel_tasks::apalis::prelude::*;
use caravel_web::{AccountPages, Web};
use sea_orm::DatabaseConnection;

use settings::{ApiDocs, BlogSettings};

/// The admin site with exactly the models this application chooses to expose.
///
/// Notes carry a row-level policy (ADR-0020): every row-touching adapter call
/// is filtered to the caller's own notes; superusers bypass the policy.
pub fn admin_site(db: DatabaseConnection, config: AdminConfig, media: Arc<dyn Storage>) -> AdminSite {
    AdminSite::new(db.clone(), config)
        .with_media(media)
        .register(SeaAdapter::<post::Model>::new(db.clone()))
        .expect("slugs are unique and media storage is set")
        .register(SeaAdapter::<note::Model>::new(db.clone()).with_row_policy(note::NoteOwnerPolicy))
        .expect("slugs are unique and media storage is set")
        // Written by visitors on the public pages; registered so that staff can moderate.
        .register(SeaAdapter::<comment::Model>::new(db))
        .expect("slugs are unique and media storage is set")
}

/// The REST API (`/api/v1/posts`, OpenAPI at `/openapi.json`, Swagger UI at `/docs`).
///
/// It authenticates with the admin's sessions and checks the admin's per-model grants, which is why the
/// admin's session cookie is widened from `/admin` to `/` (see `docs/rest-framework.md`).
pub fn rest_api(
    site: &AdminSite,
    docs: DocsConfig,
    media: Arc<dyn Storage>,
) -> caravel_rest::RestApi<DatabaseConnection> {
    let config = RestConfig { title: "Blog API".into(), docs, ..RestConfig::default() };
    rest::urls::router(site.database(), media)
        .build(&config, Arc::new(site.authenticator()), Arc::new(site.audit_sink()))
        .unwrap_or_else(|errors| panic!("invalid REST configuration: {errors:?}"))
}

/// `reset_mail`: how password reset links are sent ([`BlogSettings::reset_mail`]); without it the blog offers none.
pub fn router(
    db: DatabaseConnection,
    mut config: AdminConfig,
    settings: &BlogSettings,
    reset_mail: Option<PasswordResetMail>,
) -> Router {
    config.session_cookie_path = "/".into();
    // The jobs dashboard (ADR-0023) lives under /admin/api/jobs, behind the admin's session auth.
    let jobs = caravel_tasks::jobs::router(&config, <Blog as caravel_cli::Project>::schedules());
    // Uploaded files (ADR-0028), written by the admin and the REST API.
    let media: Arc<dyn Storage> = Arc::new(LocalStorage::new(&settings.media_dir));
    let site = admin_site(db.clone(), config.clone(), media.clone());
    // The pages ask the admin's authenticator, as REST does: the same sessions, the same CSRF check.
    let static_files = pages::static_files(settings.reload_templates);
    let templates = pages::templates(settings.reload_templates).with_static(&static_files);
    let web = Web::new(templates, Arc::new(site.authenticator()), config.trusted_origins.clone());
    // Sign-in, sign-out and password recovery for every account, on the blog's own pages (ADR-0029).
    let mut accounts = site.accounts().expect("the session cookie path is /");
    if let Some(mail) = reset_mail {
        accounts = accounts.with_password_reset(mail);
    }
    let account_pages = AccountPages::new(web.clone(), Arc::new(accounts))
        .router()
        .unwrap_or_else(|e| panic!("invalid template: {e}"));
    // The admin router carries the framework's base layers (tracing, limits,
    // security headers); the application's own routes must opt in explicitly.
    let public = caravel_http::apply_base_layers(
        Router::new()
            .route("/api/posts", get(published_posts))
            .with_state(db.clone())
            .merge(pages::router(db, web, comment_limiter(&config)))
            .merge(account_pages)
            .merge(static_files.router())
            // Covers are part of public pages. Attachments are not listed: they need a permission.
            .merge(media::public_router(MEDIA_URL, media.clone(), &[("posts", "cover")])),
    );
    let rest = rest_api(&site, settings.api_docs.config(), media).router.with_state(site.database());
    site.merge_api(jobs).merge(public).merge(rest)
}

/// Where the post covers are published.
pub const MEDIA_URL: &str = "/media";

/// For tooling that needs the registrations only (`makemigrations`, `openapi export`, ...). Nothing is stored:
/// a server gets its directory from [`BlogSettings`].
fn unused_media() -> Arc<dyn Storage> {
    Arc::new(LocalStorage::new("media"))
}

/// Shared through Redis when the admin's login limits are (`--redis-url`), otherwise per process.
fn comment_limiter(config: &AdminConfig) -> Arc<dyn RateLimit> {
    use pages::{COMMENT_WINDOW, COMMENTS_PER_WINDOW};
    if let Some(url) = &config.redis_url {
        let prefix = format!("{}:comments", config.redis_prefix);
        match RedisRateLimiter::new(url, prefix, COMMENTS_PER_WINDOW, COMMENT_WINDOW) {
            Ok(limiter) => return Arc::new(limiter),
            Err(e) => eprintln!("invalid redis_url; comment limits stay per process: {e}"),
        }
    }
    Arc::new(RateLimiter::new(COMMENTS_PER_WINDOW, COMMENT_WINDOW))
}

/// Public, unauthenticated read-only endpoint: the 25 newest published posts.
async fn published_posts(
    State(db): State<DatabaseConnection>,
) -> Result<Json<Vec<post::Model>>, axum::http::StatusCode> {
    pages::newest_published(&db).await.map(Json).map_err(|e| {
        eprintln!("published_posts: {e}");
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    })
}

pub struct Blog;

impl caravel_cli::Project for Blog {
    type Migrator = migrator::Migrator;

    fn admin_site(db: DatabaseConnection, config: AdminConfig) -> AdminSite {
        admin_site(db, config, unused_media())
    }

    /// Loads the settings once and gives them to the router (instead of overriding `Project::router`, which
    /// has no way to receive them). `runserver` and `worker` stop here, with the reason, when a setting is wrong.
    fn startup() -> Result<Startup, CliError> {
        let settings = BlogSettings::load()?;
        let mail = settings.reset_mail().map_err(CliError::Input)?;
        Ok(Startup::of::<Self>().with_router(move |db, config| router(db, config, &settings, mail)))
    }

    /// `blog openapi export`: built from the same registrations as the running API, with no database.
    fn openapi() -> Option<caravel_cli::serde_json::Value> {
        let site = admin_site(DatabaseConnection::default(), AdminConfig::default(), unused_media());
        // Who may read the served document does not change its content.
        let api = rest_api(&site, ApiDocs::default().config(), unused_media());
        Some(caravel_cli::serde_json::to_value(&*api.openapi).expect("document serializes"))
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
