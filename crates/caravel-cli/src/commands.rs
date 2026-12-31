use std::io::{BufRead, IsTerminal};

use caravel_admin::audit::{self, Actor};
use caravel_admin::groups::{self, GroupError};
use caravel_admin::permissions::{self, Action, PermissionError};
use caravel_admin::resets;
use caravel_admin::tokens::{self, TokenError};
use caravel_admin::{AdminConfig, auth, totp};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, TransactionTrait};
use sea_orm_migration::{MigrationStatus, MigratorTrait};

use crate::{Cli, Command, OpenapiCommand, Project};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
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
    Token(#[from] TokenError),
    #[error("{0}")]
    Reset(#[from] resets::ResetError),
    #[error("{0}")]
    Bind(#[from] caravel_http::BindError),
    #[error("{0}")]
    Input(String),
    #[error("{0}")]
    Settings(#[from] caravel_core::settings::SettingsError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub(crate) async fn execute<P: Project>(cli: Cli) -> Result<(), CliError> {
    // Document export is offline: do not open (or, for SQLite, create) the database for it.
    if let Command::Openapi { command: OpenapiCommand::Export { output } } = &cli.command {
        return export_openapi::<P>(output.as_deref());
    }
    let startup = match cli.command {
        Command::Runserver { .. } | Command::Worker { .. } => Some(P::startup()?),
        _ => None,
    };
    let db = caravel_orm::connect_with_pool(&cli.database_url, cli.db_max_connections).await?;
    match cli.command {
        Command::Migrate { status } => migrate::<P>(&db, status).await,
        Command::Makemigrations { name, output_dir, allow_destructive } => {
            // The diff is against the live schema: with migrations pending it would repeat them.
            let pending = P::Migrator::get_pending_migrations(&db).await?;
            if !pending.is_empty() {
                return Err(CliError::Input(format!(
                    "{} migration(s) pending; run `migrate` first",
                    pending.len()
                )));
            }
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
            let mut config = AdminConfig::default();
            config.secure_cookies = behind_tls_proxy;
            config.trusted_origins = trusted_origins;
            config.redis_url = redis_url;
            config.queue_namespace = queue_namespace;
            let app = startup.unwrap_or_else(crate::Startup::of::<P>).router(db, config);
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
            let startup = startup.unwrap_or_else(crate::Startup::of::<P>);
            startup.run_workers(rt).await.map_err(|e| CliError::Input(e.to_string()))?;
            tracing::info!("worker stopped");
            Ok(())
        }
        Command::Openapi { .. } => unreachable!("handled before connecting"),
        Command::Createsuperuser { username, email } => {
            create(&db, &username, email.as_deref(), true, true).await
        }
        Command::Createuser { username, staff, email } => {
            create(&db, &username, email.as_deref(), false, staff).await
        }
        Command::Setemail { username, email, clear: _ } => {
            let owner = find_user(&db, &username)
                .await?
                .ok_or_else(|| CliError::Input(format!("unknown user '{username}'")))?;
            let txn = db.begin().await?;
            let email = auth::set_email(&txn, owner.id, email.as_deref()).await?;
            txn.commit().await?;
            let detail = serde_json::json!({ "username": username, "before": owner.email, "after": email });
            audit::record(
                &db,
                Actor { user_id: None, username: "cli" },
                "email_changed",
                None,
                Some(i64::from(owner.id)),
                Some(detail),
            )
            .await;
            match email {
                Some(email) => println!("Email address of '{username}' set to {email}."),
                None => println!("Email address of '{username}' removed."),
            }
            Ok(())
        }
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
        Command::Createtoken { username, name, ttl } => {
            let owner = find_user(&db, &username)
                .await?
                .ok_or_else(|| CliError::Input(format!("unknown user '{username}'")))?;
            // A token acts as its owner, and an inactive owner's tokens are rejected
            // on every request, so issuance requires an active account (the admin
            // API applies the same rule).
            if !owner.is_active {
                return Err(CliError::Input(format!(
                    "user '{username}' is inactive; tokens of inactive owners are rejected on every request"
                )));
            }
            // Name length and TTL bounds are validated here (the server side is the
            // authority: `create_token` rejects them with `TokenError`).
            let (row, plaintext) = tokens::create_token(&db, owner.id, &name, ttl).await?;
            token_audit(
                &db,
                "token_created",
                serde_json::json!({
                    "token": { "id": row.id, "name": row.name, "user_id": row.user_id, "expires_at": row.expires_at },
                }),
            )
            .await;
            println!("Token #{} '{name}' created for '{username}'.", row.id);
            println!("Secret (shown once; it is never stored): {plaintext}");
            println!("Expires: {}", format_epoch(row.expires_at));
            Ok(())
        }
        Command::Revoketoken { id } => {
            let before = tokens::token_by_id(&db, id).await?.ok_or(TokenError::NoSuchToken(id))?;
            // Idempotent: revoking an already-revoked token keeps its original
            // `revoked_at` and adds no second audit row.
            let changed = tokens::revoke_token(&db, id).await?;
            if changed {
                token_audit(
                    &db,
                    "token_revoked",
                    serde_json::json!({
                        "token": { "id": before.id, "name": before.name, "user_id": before.user_id },
                        "before": tokens::token_details(&before),
                    }),
                )
                .await;
                println!("Token #{} '{}' revoked; it is refused from its next request on.", id, before.name);
            } else {
                println!("Token #{} was already revoked.", id);
            }
            Ok(())
        }
        Command::Tokens { username } => {
            let filter = match &username {
                Some(name) => Some(
                    find_user(&db, name)
                        .await?
                        .ok_or_else(|| CliError::Input(format!("unknown user '{name}'")))?
                        .id,
                ),
                None => None,
            };
            let rows: Vec<_> = tokens::list_tokens(&db)
                .await?
                .into_iter()
                .filter(|t| filter.is_none_or(|id| t.user_id == id))
                .collect();
            if rows.is_empty() {
                println!("No tokens{}.", username.as_ref().map_or(String::new(), |u| format!(" for '{u}'")));
            } else {
                let owners: std::collections::HashMap<i32, String> = auth::user::Entity::find()
                    .all(&db)
                    .await?
                    .into_iter()
                    .map(|u| (u.id, u.username))
                    .collect();
                let now = auth::now();
                for t in &rows {
                    let status = if t.revoked_at.is_some() {
                        "revoked"
                    } else if t.expires_at <= now {
                        "expired"
                    } else {
                        "active"
                    };
                    println!(
                        "#{} '{}' — owner {}, created {}, expires {}, last used {}, {status}",
                        t.id,
                        t.name,
                        owners.get(&t.user_id).map_or("unknown", String::as_str),
                        format_epoch(t.created_at),
                        format_epoch(t.expires_at),
                        t.last_used_at.map_or("never".to_owned(), format_epoch),
                    );
                }
            }
            Ok(())
        }
        Command::Resetpassword { username } => {
            let owner = find_user(&db, &username)
                .await?
                .ok_or_else(|| CliError::Input(format!("unknown user '{username}'")))?;
            // A reset token is only meaningful for an account that can sign in, so
            // issuance requires an active account (the admin API applies the same
            // rule).
            if !owner.is_active {
                return Err(CliError::Input(format!(
                    "user '{username}' is inactive; reset tokens can only be issued for active accounts"
                )));
            }
            let (row, presented) = resets::create_reset(&db, owner.id).await?;
            token_audit(
                &db,
                "reset_token_created",
                serde_json::json!({
                    "reset": { "id": row.id, "user_id": row.user_id, "username": owner.username, "expires_at": row.expires_at },
                }),
            )
            .await;
            println!("Password reset token #{} created for '{username}'.", row.id);
            println!("Token (shown once; it is never stored): {presented}");
            println!("Expires: {}", format_epoch(row.expires_at));
            println!("Single use: exchanging it sets the password and signs out every session.");
            Ok(())
        }
        Command::Resettotp { username } => {
            let owner = find_user(&db, &username)
                .await?
                .ok_or_else(|| CliError::Input(format!("unknown user '{username}'")))?;
            let txn = db.begin().await?;
            if !totp::remove(&txn, owner.id).await? {
                return Err(CliError::Input(format!("user '{username}' has no two-factor login enabled")));
            }
            auth::session::Entity::delete_many()
                .filter(auth::session::Column::UserId.eq(owner.id))
                .exec(&txn)
                .await?;
            txn.commit().await?;
            token_audit(
                &db,
                "totp_reset",
                serde_json::json!({ "user_id": owner.id, "username": owner.username }),
            )
            .await;
            println!(
                "Two-factor login of '{username}' removed; every session of the account was signed out."
            );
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
    email: Option<&str>,
    superuser: bool,
    staff: bool,
) -> Result<(), CliError> {
    // Before the password is asked for.
    email.map(auth::normalize_email).transpose()?;
    let password = read_password()?;
    let txn = db.begin().await?;
    auth::create_user(&txn, username, &password, superuser, staff).await?;
    if email.is_some() {
        let owner = find_user(&txn, username).await?.ok_or(auth::AuthError::NoSuchUser)?;
        auth::set_email(&txn, owner.id, email).await?;
    }
    txn.commit().await?;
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

async fn token_audit(db: &DatabaseConnection, event: &str, detail: serde_json::Value) {
    audit::record(db, Actor { user_id: None, username: "cli" }, event, None, None, Some(detail)).await;
}

/// An existing account, or `None`: the token commands refuse unknown owners,
/// the same rule the admin API applies server-side.
async fn find_user(
    db: &impl sea_orm::ConnectionTrait,
    username: &str,
) -> Result<Option<auth::user::Model>, CliError> {
    Ok(auth::user::Entity::find().filter(auth::user::Column::Username.eq(username)).one(db).await?)
}

/// An epoch-seconds timestamp as RFC 3339 (UTC), for human-readable output.
fn format_epoch(secs: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0)
        .map(|d| d.to_rfc3339())
        .unwrap_or_else(|| secs.to_string())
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
