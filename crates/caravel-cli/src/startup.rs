use std::fmt;
use std::pin::Pin;

use axum::Router;
use caravel_admin::AdminConfig;
use caravel_tasks::{TaskError, WorkerRuntime};
use sea_orm::DatabaseConnection;

use crate::Project;

type MakeRouter = Box<dyn FnOnce(DatabaseConnection, AdminConfig) -> Router + Send>;
type RunWorkers =
    Box<dyn FnOnce(WorkerRuntime) -> Pin<Box<dyn Future<Output = Result<(), TaskError>> + Send>> + Send>;

/// What [`Project::startup`] prepared: how to build the router and run the workers. The closures own the
/// settings they need, so nothing has to be global or read again later.
pub struct Startup {
    router: MakeRouter,
    workers: RunWorkers,
}

impl Startup {
    /// The project's own [`Project::router`] and [`Project::run_workers`].
    pub fn of<P: Project>() -> Self {
        Self { router: Box::new(P::router), workers: Box::new(|rt| Box::pin(P::run_workers(rt))) }
    }

    /// Build the application's router with this instead of [`Project::router`].
    pub fn with_router(
        mut self,
        router: impl FnOnce(DatabaseConnection, AdminConfig) -> Router + Send + 'static,
    ) -> Self {
        self.router = Box::new(router);
        self
    }

    /// Run the background workers with this instead of [`Project::run_workers`].
    pub fn with_workers<F>(mut self, workers: impl FnOnce(WorkerRuntime) -> F + Send + 'static) -> Self
    where
        F: Future<Output = Result<(), TaskError>> + Send + 'static,
    {
        self.workers = Box::new(|rt| Box::pin(workers(rt)));
        self
    }

    pub(crate) fn router(self, db: DatabaseConnection, config: AdminConfig) -> Router {
        (self.router)(db, config)
    }

    pub(crate) async fn run_workers(self, rt: WorkerRuntime) -> Result<(), TaskError> {
        (self.workers)(rt).await
    }
}

impl fmt::Debug for Startup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Startup").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn with_workers_replaces_the_projects_workers_and_owns_its_settings() {
        struct App;
        impl Project for App {
            type Migrator = NoMigrations;
            fn admin_site(db: DatabaseConnection, config: AdminConfig) -> caravel_admin::AdminSite {
                caravel_admin::AdminSite::new(db, config)
            }
            async fn run_workers(_: WorkerRuntime) -> Result<(), TaskError> {
                Err(TaskError::Worker("the project's own".into()))
            }
        }
        struct NoMigrations;
        impl sea_orm_migration::MigratorTrait for NoMigrations {
            fn migrations() -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
                vec![]
            }
        }
        let runtime = || WorkerRuntime {
            ctx: caravel_tasks::TaskContext::new(DatabaseConnection::default(), "redis://127.0.0.1:1/"),
            maintenance: Default::default(),
            schedules: vec![],
            shutdown: caravel_tasks::shutdown_on_signal(),
        };
        let own = Startup::of::<App>().run_workers(runtime()).await;
        assert!(own.unwrap_err().to_string().contains("the project's own"));

        let setting = String::from("from the settings");
        let replaced = Startup::of::<App>().with_workers(move |_| async { Err(TaskError::Worker(setting)) });
        assert!(replaced.run_workers(runtime()).await.unwrap_err().to_string().contains("from the settings"));
    }
}
