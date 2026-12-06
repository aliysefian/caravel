//! Example application: a blog whose `Post` model is managed through the admin.
//!
//! Everything a Caravel project owns is visible here: the model, the explicit
//! migrations, the admin registration, and the router.

pub mod jobs;
pub mod migrator;
pub mod post;

use axum::Router;
use axum::extract::State;
use axum::response::{Json, Redirect};
use axum::routing::get;
use caravel_admin::{AdminConfig, AdminSite};
use caravel_cli::{TaskError, WorkerRuntime};
use caravel_orm::SeaAdapter;
use caravel_tasks::apalis::layers::retry::RetryPolicy;
use caravel_tasks::apalis::prelude::*;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

/// The admin site with exactly the models this application chooses to expose.
pub fn admin_site(db: DatabaseConnection, config: AdminConfig) -> AdminSite {
    AdminSite::new(db.clone(), config).register(SeaAdapter::<post::Model>::new(db)).expect("slugs are unique")
}

pub fn router(db: DatabaseConnection, config: AdminConfig) -> Router {
    // The admin router carries the framework's base layers (tracing, limits,
    // security headers); the application's own routes must opt in explicitly.
    let public = caravel_http::apply_base_layers(
        Router::new()
            .route("/", get(|| async { Redirect::temporary("/admin/") }))
            .route("/api/posts", get(published_posts))
            .with_state(db.clone()),
    );
    admin_site(db, config).router().merge(public)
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

    /// The built-in maintenance jobs, plus this application's own `PostDigest` worker.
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
        tokio::try_join!(rt.run_maintenance(), digest)?;
        Ok(())
    }
}
