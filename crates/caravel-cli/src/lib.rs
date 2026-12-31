//! Project-side command runner.
//!
//! A Caravel project is an ordinary Rust binary whose `main` is
//! `caravel_cli::run::<MyProject>().await`. That binary then has the
//! `migrate`, `runserver` and `createsuperuser` commands, because only the
//! project knows its own migrations and models. The global `caravel` tool
//! (see `main.rs`) provides `new` and forwards the other commands to
//! `cargo run` in the project directory.

mod commands;
mod makemigrations;
mod scaffold;
mod startup;

use std::ffi::OsString;
use std::process::ExitCode;

use axum::Router;
use caravel_admin::{AdminConfig, AdminSite};
use clap::{Parser, Subcommand};
use sea_orm::DatabaseConnection;
use sea_orm_migration::MigratorTrait;

/// Typed application settings; see `docs/settings.md` and [`Project::startup`].
pub use caravel_core::settings;
pub use caravel_tasks::{DeclaredSchedule, MaintenanceOptions, TaskContext, TaskError, WorkerRuntime};
pub use commands::CliError;
pub use scaffold::{ScaffoldError, StartedApp, new_project, start_app};
pub use serde_json;
pub use startup::Startup;

/// What a project must tell the framework.
pub trait Project: 'static {
    type Migrator: MigratorTrait;

    /// The admin with exactly the models this project exposes. The CLI uses it to
    /// validate model names in `grant`/`revoke`.
    fn admin_site(db: DatabaseConnection, config: AdminConfig) -> AdminSite;

    /// Background workers, started by `caravel worker`. The default runs the built-in maintenance jobs
    /// (purging dead sessions, pruning the audit log) plus [`Project::schedules`]. Override it to run
    /// your own apalis workers beside them:
    ///
    /// ```
    /// # use caravel_cli::{TaskError, WorkerRuntime};
    /// # struct App;
    /// # struct Migrator;
    /// # impl sea_orm_migration::MigratorTrait for Migrator {
    /// #     fn migrations() -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> { vec![] }
    /// # }
    /// # async fn my_email_worker(_: &WorkerRuntime) -> Result<(), TaskError> { Ok(()) }
    /// # impl caravel_cli::Project for App {
    /// #     type Migrator = Migrator;
    /// #     fn admin_site(db: sea_orm::DatabaseConnection, config: caravel_admin::AdminConfig) -> caravel_admin::AdminSite {
    /// #         caravel_admin::AdminSite::new(db, config)
    /// #     }
    /// async fn run_workers(rt: WorkerRuntime) -> Result<(), TaskError> {
    ///     tokio::try_join!(rt.run_maintenance(), rt.run_schedules(), my_email_worker(&rt))?;
    ///     Ok(())
    /// }
    /// # }
    /// ```
    fn run_workers(rt: WorkerRuntime) -> impl std::future::Future<Output = Result<(), TaskError>> + Send {
        async move {
            tokio::try_join!(rt.run_maintenance(), rt.run_schedules())?;
            Ok(())
        }
    }

    /// The project's cron schedules (ADR-0023), run by `caravel worker` beside the maintenance jobs.
    /// Empty by default. Each schedule enqueues its job exactly once per tick across all worker
    /// instances; invalid expressions are a startup error.
    fn schedules() -> Vec<DeclaredSchedule> {
        Vec::new()
    }

    /// The OpenAPI document of the project's REST API, for `openapi export`. `None` (the default) means the
    /// project has no REST API. It is built **without a database connection** (pass
    /// `DatabaseConnection::default()` when constructing resources), so exporting never touches a database.
    fn openapi() -> Option<serde_json::Value> {
        None
    }

    /// The full application router. Override to add your own routes; remember to wrap
    /// them with `caravel_http::apply_base_layers`.
    fn router(db: DatabaseConnection, config: AdminConfig) -> Router {
        Self::admin_site(db, config).router()
    }

    /// Called once by the commands that serve traffic (`runserver`, `worker`) before they touch the
    /// database. Load the application's settings here and move them into what needs them; an error stops
    /// the command with that message. The default uses [`Project::router`] and [`Project::run_workers`].
    ///
    /// ```
    /// # use caravel_admin::AdminConfig;
    /// # use caravel_cli::{CliError, Startup, settings::SettingsLoader};
    /// # use sea_orm::DatabaseConnection;
    /// # type Settings = std::collections::BTreeMap<String, String>;
    /// # struct App;
    /// # struct Migrator;
    /// # impl sea_orm_migration::MigratorTrait for Migrator {
    /// #     fn migrations() -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> { vec![] }
    /// # }
    /// # fn router(_: DatabaseConnection, _: AdminConfig, _: &Settings) -> axum::Router { axum::Router::new() }
    /// # impl caravel_cli::Project for App {
    /// #     type Migrator = Migrator;
    /// #     fn admin_site(db: sea_orm::DatabaseConnection, config: caravel_admin::AdminConfig) -> caravel_admin::AdminSite {
    /// #         caravel_admin::AdminSite::new(db, config)
    /// #     }
    /// fn startup() -> Result<Startup, CliError> {
    ///     let settings: Settings = SettingsLoader::new("SHOP").optional_file("shop.toml").load()?;
    ///     Ok(Startup::of::<Self>().with_router(move |db, config| router(db, config, &settings)))
    /// }
    /// # }
    /// ```
    fn startup() -> Result<Startup, CliError>
    where
        Self: Sized,
    {
        Ok(Startup::of::<Self>())
    }
}

pub const DEFAULT_DATABASE_URL: &str = "sqlite://db.sqlite3?mode=rwc";

#[derive(Parser)]
#[command(version, about = "Caravel project commands")]
pub struct Cli {
    /// SQLite database URL.
    #[arg(long, env = "DATABASE_URL", default_value = DEFAULT_DATABASE_URL, global = true)]
    pub database_url: String,
    /// Maximum database pool size. Default: SeaORM's (1 for SQLite files, 10 for PostgreSQL).
    #[arg(long, env = "CARAVEL_DB_MAX_CONNECTIONS", global = true, value_parser = clap::value_parser!(u32).range(1..=200))]
    pub db_max_connections: Option<u32>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
#[non_exhaustive]
pub enum Command {
    /// Apply all pending migrations (explicit, version-controlled; never destructive on its own).
    Migrate {
        /// List migrations and their status instead of applying them.
        #[arg(long)]
        status: bool,
    },
    /// Generate a reviewable SeaORM migration from registered models and the current schema.
    Makemigrations {
        /// Stable descriptive suffix, for example `add_publish_date`.
        #[arg(long)]
        name: String,
        /// Directory where the Rust migration file is written.
        #[arg(long, default_value = "src/migrator")]
        output_dir: std::path::PathBuf,
        /// Permit generation of a guarded file for destructive or manual-review changes.
        #[arg(long)]
        allow_destructive: bool,
    },
    /// Start the server. Binds to localhost unless told it sits behind a TLS proxy.
    Runserver {
        #[arg(long, default_value = "127.0.0.1:8000")]
        addr: std::net::SocketAddr,
        /// Assert that a TLS-terminating reverse proxy fronts this process.
        /// Allows non-loopback binds and marks session cookies `Secure`.
        #[arg(long)]
        behind_tls_proxy: bool,
        /// Additional trusted `Origin` (e.g. https://admin.example.com). Repeatable.
        #[arg(long = "trusted-origin")]
        trusted_origins: Vec<String>,
        /// Share login rate limits between instances via Redis, e.g. `redis://127.0.0.1:6379/0`.
        #[arg(long, env = "REDIS_URL")]
        redis_url: Option<String>,
        /// Queue-name prefix the workers use (`worker --queue-namespace`); the jobs dashboard reads this namespace.
        #[arg(long, default_value = "caravel")]
        queue_namespace: String,
    },
    /// Run background workers (like `celery worker`): the built-in maintenance jobs plus any the project
    /// adds. Needs Redis. Stops cleanly on Ctrl-C / SIGTERM.
    Worker {
        #[arg(long, env = "REDIS_URL")]
        redis_url: String,
        /// Delete audit-log entries older than this many days. Off by default: deleting evidence is opt-in.
        #[arg(long, env = "CARAVEL_AUDIT_RETENTION_DAYS")]
        audit_retention_days: Option<u32>,
        /// Queue-name prefix; applications sharing one Redis must use different ones.
        #[arg(long, default_value = "caravel")]
        queue_namespace: String,
    },
    /// OpenAPI tooling for the project's REST API.
    Openapi {
        #[command(subcommand)]
        command: OpenapiCommand,
    },
    /// Create a fully privileged administrator. The password is read from the terminal
    /// (hidden) or, when stdin is not a terminal, from the first line of stdin.
    Createsuperuser {
        #[arg(long)]
        username: String,
        /// Where password reset links may be mailed.
        #[arg(long)]
        email: Option<String>,
    },
    /// Create a restricted account that can do nothing until `grant`ed permissions.
    Createuser {
        #[arg(long)]
        username: String,
        /// Allow signing in to `/admin/` (without it the account gets 403 on every admin route).
        #[arg(long)]
        staff: bool,
        /// Where password reset links may be mailed.
        #[arg(long)]
        email: Option<String>,
    },
    /// Set or remove an account's email address, where password reset links
    /// are mailed. Links that were already sent stop working.
    #[command(group(clap::ArgGroup::new("address").required(true)))]
    Setemail {
        #[arg(long)]
        username: String,
        #[arg(long, group = "address")]
        email: Option<String>,
        /// Remove the address.
        #[arg(long, group = "address")]
        clear: bool,
    },
    /// Grant a user actions on a model: `--actions view,add,change,delete` or `all`.
    Grant {
        #[arg(long)]
        username: String,
        /// Model slug, e.g. `posts`; must be registered in the project's admin.
        #[arg(long)]
        model: String,
        #[arg(long)]
        actions: String,
    },
    /// Remove previously granted actions.
    Revoke {
        #[arg(long)]
        username: String,
        #[arg(long)]
        model: String,
        #[arg(long)]
        actions: String,
    },
    /// Show a user's privileges: direct grants and which come from groups.
    Permissions {
        #[arg(long)]
        username: String,
    },
    /// Create a group: a named bundle of grants that its members inherit.
    Creategroup {
        #[arg(long)]
        name: String,
    },
    /// Delete a group, its memberships and its grants (one transaction).
    Deletegroup {
        #[arg(long)]
        name: String,
    },
    /// Grant actions on a model to a group.
    Groupgrant {
        #[arg(long)]
        group: String,
        /// Model slug, e.g. `posts`; must be registered in the project's admin.
        #[arg(long)]
        model: String,
        #[arg(long)]
        actions: String,
    },
    /// Remove actions on a model from a group.
    Grouprevoke {
        #[arg(long)]
        group: String,
        #[arg(long)]
        model: String,
        #[arg(long)]
        actions: String,
    },
    /// Add a user to a group: the member inherits the group's grants.
    Addgroup {
        #[arg(long)]
        username: String,
        #[arg(long)]
        group: String,
    },
    /// Remove a user from a group.
    Removegroup {
        #[arg(long)]
        username: String,
        #[arg(long)]
        group: String,
    },
    /// Issue a bearer / API token for a user (REST clients present it as
    /// `Authorization: Bearer cv_…`). The secret is printed exactly once and
    /// is never stored; the token acts as its owner and expires at `--ttl`.
    Createtoken {
        #[arg(long)]
        username: String,
        /// Label for the token, 1–100 characters.
        #[arg(long, default_value = "cli")]
        name: String,
        /// Lifetime in seconds, 1–315360000.
        #[arg(long, default_value_t = caravel_admin::tokens::DEFAULT_TTL_SECS)]
        ttl: i64,
    },
    /// Revoke a bearer / API token by id. Idempotent: revoking an already
    /// revoked token keeps its original revocation time.
    Revoketoken {
        #[arg(long)]
        id: i32,
    },
    /// List bearer / API tokens, oldest first, with their lifecycle.
    Tokens {
        /// Show only this user's tokens.
        #[arg(long)]
        username: Option<String>,
    },
    /// Issue a single-use password reset token for a user. The token is shown
    /// once and is never stored; exchanging it (via the public
    /// `POST /admin/api/reset-password` endpoint) sets the account's password
    /// and signs out every session. Issuing supersedes the account's
    /// outstanding tokens.
    Resetpassword {
        #[arg(long)]
        username: String,
    },
    /// Remove a user's second factor (two-factor login) and sign them out
    /// everywhere, for an owner who lost both the device and the recovery
    /// codes. The password alone is then enough to sign in.
    Resettotp {
        #[arg(long)]
        username: String,
    },
}

#[derive(Subcommand)]
#[non_exhaustive]
pub enum OpenapiCommand {
    /// Print the OpenAPI document (JSON), or write it to a file. Needs no database.
    Export {
        /// Write to this file instead of standard output.
        #[arg(long, short)]
        output: Option<std::path::PathBuf>,
    },
}

/// Entry point for project binaries.
pub async fn run<P: Project>() -> ExitCode {
    run_with::<P>(std::env::args_os()).await
}

pub async fn run_with<P: Project>(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let cli = match Cli::try_parse_from(args) {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return ExitCode::from(u8::try_from(e.exit_code()).unwrap_or(2));
        }
    };
    init_tracing();
    match commands::execute::<P>(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn")),
        )
        .try_init();
}
