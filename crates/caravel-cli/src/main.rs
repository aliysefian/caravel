//! The global `caravel` tool.
//!
//! `new` creates a project. `migrate`, `runserver` and `createsuperuser`
//! belong to the project binary (it alone knows the project's migrations and
//! models), so here they are forwarded to `cargo run` in the current directory.

#[cfg(unix)]
mod reload;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "caravel", version, about = "Caravel command-line tool")]
struct Args {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new project directory with a working example model.
    New {
        name: String,
        /// Directory containing the Caravel `crates/` (defaults to the checkout this tool was built from).
        #[arg(long)]
        framework_path: Option<PathBuf>,
    },
    /// Add an app (models, migration, serializers, views, urls, permissions, services, admin) to the current
    /// project under `src/<name>/`. Prints the explicit wiring edits; changes nothing else.
    Startapp {
        /// Lowercase name, also the URL segment and table name (e.g. `tickets`).
        name: String,
        /// Model type name (default: CamelCase of the app name).
        #[arg(long)]
        model: Option<String>,
    },
    /// Forwarded to the project: apply pending migrations.
    #[command(disable_help_flag = true)]
    Migrate {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: generate a reviewable migration file.
    #[command(disable_help_flag = true)]
    Makemigrations {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: start the server. With `--reload` (development only), rebuild and restart it
    /// whenever a file of the project changes.
    #[command(disable_help_flag = true)]
    Runserver {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: OpenAPI tooling (`openapi export`).
    #[command(disable_help_flag = true)]
    Openapi {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: create an administrator.
    #[command(disable_help_flag = true)]
    Createsuperuser {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: run background workers.
    #[command(disable_help_flag = true)]
    Worker {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: create a restricted account.
    #[command(disable_help_flag = true)]
    Createuser {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: grant a user actions on a model.
    #[command(disable_help_flag = true)]
    Grant {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: revoke granted actions.
    #[command(disable_help_flag = true)]
    Revoke {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: show a user's privileges (direct grants and which come from groups).
    #[command(disable_help_flag = true)]
    Permissions {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: create a group (a named bundle of grants).
    #[command(disable_help_flag = true)]
    Creategroup {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: delete a group, its memberships and its grants.
    #[command(disable_help_flag = true)]
    Deletegroup {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: grant actions on a model to a group.
    #[command(disable_help_flag = true)]
    Groupgrant {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: remove actions on a model from a group.
    #[command(disable_help_flag = true)]
    Grouprevoke {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: add a user to a group.
    #[command(disable_help_flag = true)]
    Addgroup {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: remove a user from a group.
    #[command(disable_help_flag = true)]
    Removegroup {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: issue a bearer / API token for a user.
    #[command(disable_help_flag = true)]
    Createtoken {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: revoke a bearer / API token by id.
    #[command(disable_help_flag = true)]
    Revoketoken {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: list bearer / API tokens.
    #[command(disable_help_flag = true)]
    Tokens {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: issue a single-use password reset token for a user.
    #[command(disable_help_flag = true)]
    Resetpassword {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Forwarded to the project: remove a user's second factor.
    #[command(disable_help_flag = true)]
    Resettotp {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

fn main() -> ExitCode {
    match Args::parse().command {
        Cmd::New { name, framework_path } => {
            match caravel_cli::new_project(Path::new("."), &name, framework_path.as_deref()) {
                Ok(dir) => {
                    println!(
                        "Created {}.\nNext:\n  cd {name}\n  caravel migrate\n  caravel createsuperuser --username admin\n  caravel runserver",
                        dir.display()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Cmd::Startapp { name, model } => {
            match caravel_cli::start_app(Path::new("."), &name, model.as_deref()) {
                Ok(app) => {
                    println!("{}", app.instructions());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Cmd::Migrate { args } => forward("migrate", args),
        Cmd::Makemigrations { args } => forward("makemigrations", args),
        Cmd::Runserver { args } => runserver(args),
        Cmd::Createsuperuser { args } => forward("createsuperuser", args),
        Cmd::Openapi { args } => forward("openapi", args),
        Cmd::Worker { args } => forward("worker", args),
        Cmd::Createuser { args } => forward("createuser", args),
        Cmd::Grant { args } => forward("grant", args),
        Cmd::Revoke { args } => forward("revoke", args),
        Cmd::Permissions { args } => forward("permissions", args),
        Cmd::Creategroup { args } => forward("creategroup", args),
        Cmd::Deletegroup { args } => forward("deletegroup", args),
        Cmd::Groupgrant { args } => forward("groupgrant", args),
        Cmd::Grouprevoke { args } => forward("grouprevoke", args),
        Cmd::Addgroup { args } => forward("addgroup", args),
        Cmd::Removegroup { args } => forward("removegroup", args),
        Cmd::Createtoken { args } => forward("createtoken", args),
        Cmd::Revoketoken { args } => forward("revoketoken", args),
        Cmd::Tokens { args } => forward("tokens", args),
        Cmd::Resetpassword { args } => forward("resetpassword", args),
        Cmd::Resettotp { args } => forward("resettotp", args),
    }
}

/// `--reload` is this tool's own flag: the project binary does not know it and never sees it.
fn runserver(mut args: Vec<String>) -> ExitCode {
    let given = args.len();
    args.retain(|arg| arg != "--reload");
    if args.len() == given {
        return forward("runserver", args);
    }
    if !in_project() {
        return ExitCode::FAILURE;
    }
    #[cfg(unix)]
    return reload::run(Path::new("."), &args);
    #[cfg(not(unix))]
    {
        eprintln!("error: --reload is only available on Unix systems");
        ExitCode::FAILURE
    }
}

fn in_project() -> bool {
    let found = Path::new("Cargo.toml").is_file();
    if !found {
        eprintln!("error: no Cargo.toml in the current directory; run this from a Caravel project");
    }
    found
}

fn forward(command: &str, args: Vec<String>) -> ExitCode {
    if !in_project() {
        return ExitCode::FAILURE;
    }
    match Command::new("cargo").args(["run", "--quiet", "--", command]).args(args).status() {
        Ok(s) if s.success() => ExitCode::SUCCESS,
        Ok(s) => ExitCode::from(u8::try_from(s.code().unwrap_or(1)).unwrap_or(1)),
        Err(e) => {
            eprintln!("error: could not run cargo: {e}");
            ExitCode::FAILURE
        }
    }
}
