use std::io::{BufRead, IsTerminal};

use caravel_admin::audit::{self, Actor};
use caravel_admin::groups::{self, GroupError};
use caravel_admin::permissions::{self, Action, PermissionError};
use caravel_admin::{AdminConfig, auth};
use sea_orm::DatabaseConnection;
use sea_orm_migration::{MigrationStatus, MigratorTrait};

use crate::{Cli, Command, OpenapiCommand, Project};

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("database: {0}")]
    Db(#[from] sea_orm::DbErr),
    #[error("{0}")]
    Auth(#[from] auth::AuthError),
    #[error("{0}")]
    Permission(#[from] PermissionError),
    #[error("{0}")]
    Group(#[from] GroupError),
    #[error("{0}")]
    Bind(#[from] caravel_http::BindError),
    #[error("{0}")]
    Input(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub(crate) async fn execute<P: Project>(cli: Cli) -> Result<(), CliError> {
    // Document export is offline: do not open (or, for SQLite, create) the database for it.
    if let Command::Openapi { command: OpenapiCommand::Export { output } } = &cli.command {
        return export_openapi::<P>(output.as_deref());
    }
    let db = caravel_orm::connect_with_pool(&cli.database_url, cli.db_max_connections).await?;
    match cli.command {
        Command::Migrate { status } => migrate::<P>(&db, status).await,
        Command::Makemigrations { name, output_dir, allow_destructive } => {
            let site = P::admin_site(db.clone(), AdminConfig::default());
            crate::makemigrations::generate(
                &db,
                &site.model_definitions(),
                &name,
                &output_dir,
                allow_destructive,
            )
            .await?;
            Ok(())
        }
        Command::Runserver { addr, behind_tls_proxy, trusted_origins, redis_url, queue_namespace } => {
            caravel_http::check_bind_policy(addr, behind_tls_proxy)?;
            let pending = P::Migrator::get_pending_migrations(&db).await?;
            if !pending.is_empty() {
                return Err(CliError::Input(format!(
                    "{} migration(s) pending; run `migrate` first",
                    pending.len()
                )));
            }
            if let Some(url) = &redis_url {
                // Fail at startup on a malformed URL rather than silently degrading later.
                redis::Client::open(url.as_str())
                    .map_err(|e| CliError::Input(format!("invalid --redis-url: {e}")))?;
            }
            let config = AdminConfig {
                secure_cookies: behind_tls_proxy,
                trusted_origins,
                redis_url,
                queue_namespace,
                ..Default::default()
            };
            let app = P::router(db, config);
            caravel_http::serve(addr, behind_tls_proxy, app).await?;
            Ok(())
        }
        Command::Worker { redis_url, audit_retention_days, queue_namespace } => {
            redis::Client::open(redis_url.as_str())
                .map_err(|e| CliError::Input(format!("invalid --redis-url: {e}")))?;
            let pending = P::Migrator::get_pending_migrations(&db).await?;
            if !pending.is_empty() {
                return Err(CliError::Input(format!(
                    "{} migration(s) pending; run `migrate` first",
                    pending.len()
                )));
            }
            let rt = caravel_tasks::WorkerRuntime {
                ctx: caravel_tasks::TaskContext::new(db, redis_url).with_namespace(queue_namespace),
                maintenance: caravel_tasks::MaintenanceOptions { audit_retention_days, ..Default::default() },
                schedules: P::schedules(),
                shutdown: caravel_tasks::shutdown_on_signal(),
            };
            tracing::info!("worker started; press Ctrl-C to stop");
            P::run_workers(rt).await.map_err(|e| CliError::Input(e.to_string()))?;
            tracing::info!("worker stopped");
            Ok(())
        }
        Command::Openapi { .. } => unreachable!("handled before connecting"),
        Command::Createsuperuser { username } => create(&db, &username, true, true).await,
        Command::Createuser { username, staff } => create(&db, &username, false, staff).await,
        Command::Grant { username, model, actions } => {
            let actions = parse_actions(&actions)?;
            check_model::<P>(&db, &model)?;
            let added = permissions::grant(&db, &username, &model, &actions).await?;
            if !added.is_empty() {
                let names: Vec<_> = added.iter().map(|a| a.as_str()).collect();
                cli_audit(&db, "permission_granted", &username, &model, &names).await;
            }
            println!("Granted {} new action(s) on '{model}' to '{username}'.", added.len());
            Ok(())
        }
        Command::Revoke { username, model, actions } => {
            let actions = parse_actions(&actions)?;
            let removed = permissions::revoke(&db, &username, &model, &actions).await?;
            if removed > 0 {
                let names: Vec<_> = actions.iter().map(|a| a.as_str()).collect();
                cli_audit(&db, "permission_revoked", &username, &model, &names).await;
            }
            println!("Revoked {removed} grant(s) on '{model}' from '{username}'.");
            Ok(())
        }
        Command::Permissions { username } => {
            let (superuser, grants) = permissions::describe(&db, &username).await?;
            if superuser {
                println!("{username}: superuser (all models, all actions, audit log)");
            } else if grants.is_empty() {
                println!("{username}: no permissions");
            } else {
                println!("{username}:");
                for (slug, action, via) in grants {
                    match via {
                        Some(names) => println!("  {slug}: {} (via {names})", action.as_str()),
                        None => println!("  {slug}: {} (direct)", action.as_str()),
                    }
                }
            }
            Ok(())
        }
        Command::Creategroup { name } => {
            groups::create_group(&db, &name).await?;
            group_audit(&db, "group_created", serde_json::json!({ "group": name })).await;
            println!("Group '{name}' created.");
            Ok(())
        }
        Command::Deletegroup { name } => {
            groups::delete_group(&db, &name).await?;
            group_audit(&db, "group_deleted", serde_json::json!({ "group": name })).await;
            println!("Group '{name}' deleted (memberships and grants removed).");
            Ok(())
        }
        Command::Groupgrant { group, model, actions } => {
            let actions = parse_actions(&actions)?;
            check_model::<P>(&db, &model)?;
            let added = groups::grant(&db, &group, &model, &actions).await?;
            if !added.is_empty() {
                let names: Vec<_> = added.iter().map(|a| a.as_str()).collect();
                group_audit(
                    &db,
                    "group_permission_granted",
                    serde_json::json!({ "group": group, "actions": names }),
                )
                .await;
            }
            println!("Granted {} new action(s) on '{model}' to group '{group}'.", added.len());
            Ok(())
        }
        Command::Grouprevoke { group, model, actions } => {
            let actions = parse_actions(&actions)?;
            let removed = groups::revoke(&db, &group, &model, &actions).await?;
            if removed > 0 {
                let names: Vec<_> = actions.iter().map(|a| a.as_str()).collect();
                group_audit(
                    &db,
                    "group_permission_revoked",
                    serde_json::json!({ "group": group, "actions": names }),
                )
                .await;
            }
            println!("Revoked {removed} grant(s) on '{model}' from group '{group}'.");
            Ok(())
        }
        Command::Addgroup { username, group } => {
            if groups::add_member(&db, &username, &group).await? {
                group_audit(&db, "group_joined", serde_json::json!({ "username": username, "group": group }))
                    .await;
                println!("Added '{username}' to group '{group}'.");
            } else {
                println!("'{username}' is already in group '{group}'.");
            }
            Ok(())
        }
        Command::Removegroup { username, group } => {
            if groups::remove_member(&db, &username, &group).await? > 0 {
                group_audit(&db, "group_left", serde_json::json!({ "username": username, "group": group }))
                    .await;
                println!("Removed '{username}' from group '{group}'.");
            } else {
                println!("'{username}' was not in group '{group}'.");
            }
            Ok(())
        }
    }
}

async fn migrate<P: Project>(db: &DatabaseConnection, status: bool) -> Result<(), CliError> {
    if status {
        for m in P::Migrator::get_migration_with_status(db).await? {
            let s = match m.status() {
                MigrationStatus::Applied => "applied",
                MigrationStatus::Pending => "pending",
            };
            println!("[{s}] {}", m.name());
        }
        return Ok(());
    }
    let pending = P::Migrator::get_pending_migrations(db).await?.len();
    P::Migrator::up(db, None).await?;
    println!("Applied {pending} migration(s).");
    Ok(())
}

fn read_password() -> Result<String, CliError> {
    if std::io::stdin().is_terminal() {
        let a = rpassword::prompt_password("Password: ")?;
        let b = rpassword::prompt_password("Password (again): ")?;
        if a != b {
            return Err(CliError::Input("passwords do not match".into()));
        }
        Ok(a)
    } else {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        Ok(line.trim_end_matches(['\n', '\r']).to_owned())
    }
}

async fn create(
    db: &DatabaseConnection,
    username: &str,
    superuser: bool,
    staff: bool,
) -> Result<(), CliError> {
    let password = read_password()?;
    auth::create_user(db, username, &password, superuser, staff).await?;
    let event = if superuser { "superuser_created" } else { "user_created" };
    audit::record(
        db,
        Actor { user_id: None, username: "cli" },
        event,
        None,
        None,
        Some(serde_json::json!({ "username": username })),
    )
    .await;
    println!("{} '{username}' created.", if superuser { "Administrator" } else { "User" });
    Ok(())
}

fn parse_actions(s: &str) -> Result<Vec<Action>, CliError> {
    Action::parse_list(s).map_err(CliError::Input)
}

/// Reject typos: the slug must belong to a model the project actually registers.
fn check_model<P: Project>(db: &DatabaseConnection, slug: &str) -> Result<(), CliError> {
    let known = P::admin_site(db.clone(), AdminConfig::default()).model_slugs();
    if known.contains(&slug) {
        Ok(())
    } else {
        Err(CliError::Input(format!("unknown model '{slug}'; registered models: {}", known.join(", "))))
    }
}

async fn cli_audit(db: &DatabaseConnection, event: &str, target: &str, model: &str, actions: &[&str]) {
    let detail = serde_json::json!({ "username": target, "actions": actions });
    audit::record(db, Actor { user_id: None, username: "cli" }, event, Some(model), None, Some(detail)).await;
}

async fn group_audit(db: &DatabaseConnection, event: &str, detail: serde_json::Value) {
    audit::record(db, Actor { user_id: None, username: "cli" }, event, None, None, Some(detail)).await;
}

fn export_openapi<P: Project>(output: Option<&std::path::Path>) -> Result<(), CliError> {
    let doc =
        P::openapi().ok_or_else(|| CliError::Input("this project does not define a REST API".into()))?;
    let mut text = serde_json::to_string_pretty(&doc).map_err(|e| CliError::Input(e.to_string()))?;
    text.push('\n');
    match output {
        Some(path) => {
            std::fs::write(path, text)?;
            eprintln!("Wrote {}", path.display());
        }
        None => print!("{text}"),
    }
    Ok(())
}
