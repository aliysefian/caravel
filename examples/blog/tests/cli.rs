//! Command-runner behaviour (`migrate`, `runserver` policy) through the library API.

use std::io::Write;
use std::process::{Command, ExitCode, Stdio};

use blog::Blog;
use caravel_admin::{AdminConfig, AdminSite};
use caravel_cli::{Project, run_with};
use caravel_orm::testing::TestDatabase;
use sea_orm::{ConnectionTrait, DatabaseConnection};
use sea_orm_migration::prelude::*;

fn args(url: &str, rest: &[&str]) -> Vec<std::ffi::OsString> {
    ["blog", "--database-url", url].iter().chain(rest).map(Into::into).collect()
}

/// A table exists iff selecting from it works (portable across SQLite and PostgreSQL).
async fn table_exists(url: &str, table: &str) -> bool {
    let db = caravel_orm::connect(url).await.unwrap();
    db.execute_unprepared(&format!("SELECT 1 FROM {table} LIMIT 1")).await.is_ok()
}

/// The `(is_staff, is_superuser)` flags of an account the CLI created.
async fn account_flags(url: &str, username: &str) -> (bool, bool) {
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    let db = caravel_orm::connect(url).await.unwrap();
    let u = caravel_admin::auth::user::Entity::find()
        .filter(caravel_admin::auth::user::Column::Username.eq(username))
        .one(&db)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("no user {username:?}"));
    (u.is_staff, u.is_superuser)
}

#[tokio::test]
async fn migrate_applies_and_is_idempotent() {
    let t = TestDatabase::new().await;
    let url = t.url.clone();
    assert!(!table_exists(&url, "blog_posts").await);
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    assert!(table_exists(&url, "blog_posts").await);
    assert!(table_exists(&url, "admin_users").await);
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    assert_eq!(run_with::<Blog>(args(&url, &["migrate", "--status"])).await, ExitCode::SUCCESS);
}

#[tokio::test]
async fn runserver_refuses_public_bind_without_proxy_flag() {
    let t = TestDatabase::new().await;
    let url = t.url.clone();
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    let code = run_with::<Blog>(args(&url, &["runserver", "--addr", "0.0.0.0:18999"])).await;
    assert_eq!(code, ExitCode::FAILURE);
}

/// `createuser` makes a non-staff account unless `--staff` is given; `createsuperuser` is
/// always staff (and superuser). Only staff accounts can reach `/admin/` (ADR-0021). The
/// password is read from the first line of stdin, so the real binary runs as a subprocess.
#[tokio::test]
async fn createuser_staff_flag_decides_admin_access() {
    let t = TestDatabase::new().await;
    let url = t.url.clone();
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);

    let create = |subcommand: &[&str]| -> std::process::Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_blog"))
            .args(["--database-url", &url])
            .args(subcommand)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"a long enough password\n").unwrap();
        child.wait_with_output().unwrap()
    };

    assert!(create(&["createuser", "--username", "plain"]).status.success());
    assert!(create(&["createuser", "--username", "staffer", "--staff"]).status.success());
    assert!(create(&["createsuperuser", "--username", "root"]).status.success());
    // A missing username is a usage error, not a half-created account.
    assert!(!create(&["createuser"]).status.success());

    assert_eq!(account_flags(&url, "plain").await, (false, false), "createuser defaults to non-staff");
    assert_eq!(account_flags(&url, "staffer").await, (true, false));
    assert_eq!(account_flags(&url, "root").await, (true, true));
}

#[tokio::test]
async fn runserver_refuses_to_start_with_pending_migrations() {
    let t = TestDatabase::new().await;
    let code = run_with::<Blog>(args(&t.url, &["runserver", "--addr", "127.0.0.1:18998"])).await;
    assert_eq!(code, ExitCode::FAILURE);
}

fn generated_file(dir: &std::path::Path) -> std::path::PathBuf {
    let files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .collect();
    assert_eq!(files.len(), 1, "expected one generated migration: {files:?}");
    files[0].clone()
}

/// The blog's models over a schema that has only the framework's own tables.
struct NewModels;

struct FrameworkOnly;

impl MigratorTrait for FrameworkOnly {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        caravel_admin::migrations()
    }
}

impl Project for NewModels {
    type Migrator = FrameworkOnly;

    fn admin_site(db: DatabaseConnection, config: AdminConfig) -> AdminSite {
        <Blog as Project>::admin_site(db, config)
    }
}

#[tokio::test]
async fn makemigrations_refuses_to_run_while_migrations_are_pending() {
    let t = TestDatabase::new().await;
    let output = tempfile::tempdir().unwrap();
    let command = ["makemigrations", "--name", "too_early", "--output-dir", output.path().to_str().unwrap()];
    assert_eq!(run_with::<Blog>(args(&t.url, &command)).await, ExitCode::FAILURE);
    assert_eq!(std::fs::read_dir(output.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn makemigrations_generates_an_initial_file_and_registers_it() {
    let t = TestDatabase::new().await;
    assert_eq!(run_with::<NewModels>(args(&t.url, &["migrate"])).await, ExitCode::SUCCESS);
    let root = tempfile::tempdir().unwrap();
    let output = root.path().join("migrator");
    let migrator = root.path().join("migrator.rs");
    std::fs::write(&migrator, "mod m0001_a;\n\nfn migrations() {\n    let mut m = base();\n    m\n}\n")
        .unwrap();
    let command = ["makemigrations", "--name", "initial_posts", "--output-dir", output.to_str().unwrap()];
    assert_eq!(run_with::<NewModels>(args(&t.url, &command)).await, ExitCode::SUCCESS);
    let generated = generated_file(&output);
    let module = generated.file_stem().unwrap().to_str().unwrap();
    let registered = std::fs::read_to_string(&migrator).unwrap();
    assert!(registered.contains(&format!("mod {module};\n")));
    assert!(registered.contains(&format!("    m.push(Box::new({module}::Migration));\n    m\n")));
    let source = std::fs::read_to_string(generated).unwrap();
    assert!(source.contains("m.create_table"));
    assert!(source.contains("blog_posts"));
    assert!(source.contains("string_len(200)"));
    assert!(!source.contains("ALLOW_DESTRUCTIVE"));
}

#[tokio::test]
async fn makemigrations_is_a_noop_when_models_match_the_schema() {
    let t = TestDatabase::new().await;
    assert_eq!(run_with::<Blog>(args(&t.url, &["migrate"])).await, ExitCode::SUCCESS);
    let output = tempfile::tempdir().unwrap();
    let command = ["makemigrations", "--name", "no_changes", "--output-dir", output.path().to_str().unwrap()];
    assert_eq!(run_with::<Blog>(args(&t.url, &command)).await, ExitCode::SUCCESS);
    assert_eq!(std::fs::read_dir(output.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn makemigrations_requires_two_explicit_steps_for_destructive_drift() {
    let t = TestDatabase::new().await;
    assert_eq!(run_with::<Blog>(args(&t.url, &["migrate"])).await, ExitCode::SUCCESS);
    t.db.execute_unprepared("ALTER TABLE blog_posts ADD COLUMN legacy TEXT").await.unwrap();
    let output = tempfile::tempdir().unwrap();
    let base = ["makemigrations", "--name", "remove_legacy", "--output-dir", output.path().to_str().unwrap()];
    assert_eq!(run_with::<Blog>(args(&t.url, &base)).await, ExitCode::FAILURE);
    assert_eq!(std::fs::read_dir(output.path()).unwrap().count(), 0);

    let mut allowed = base.to_vec();
    allowed.push("--allow-destructive");
    assert_eq!(run_with::<Blog>(args(&t.url, &allowed)).await, ExitCode::SUCCESS);
    let source = std::fs::read_to_string(generated_file(output.path())).unwrap();
    assert!(source.contains("legacy"));
    assert!(source.contains("const ALLOW_DESTRUCTIVE: bool = false"));
    assert!(source.contains("replace this placeholder"));
}

#[tokio::test]
async fn grant_revoke_and_permissions_commands_work_and_are_audited() {
    use caravel_admin::{audit::entity as audit_log, auth};
    use sea_orm::EntityTrait;

    let t = TestDatabase::new().await;
    let url = t.url.clone();
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    let db = caravel_orm::connect(&url).await.unwrap();
    auth::create_user(&db, "carol", "a long enough password", false, false).await.unwrap();

    // Typos in the model name or action are rejected, not silently stored.
    for bad in [
        ["grant", "--username", "carol", "--model", "psots", "--actions", "view"],
        ["grant", "--username", "carol", "--model", "posts", "--actions", "view,destroy"],
        ["grant", "--username", "nobody", "--model", "posts", "--actions", "view"],
    ] {
        assert_eq!(run_with::<Blog>(args(&url, &bad)).await, ExitCode::FAILURE, "{bad:?}");
    }

    let grant = ["grant", "--username", "carol", "--model", "posts", "--actions", "view,change"];
    assert_eq!(run_with::<Blog>(args(&url, &grant)).await, ExitCode::SUCCESS);
    let (superuser, grants) = caravel_admin::permissions::describe(&db, "carol").await.unwrap();
    assert!(!superuser);
    assert_eq!(grants.len(), 2);
    assert_eq!(
        run_with::<Blog>(args(&url, &["permissions", "--username", "carol"])).await,
        ExitCode::SUCCESS
    );

    let revoke = ["revoke", "--username", "carol", "--model", "posts", "--actions", "change"];
    assert_eq!(run_with::<Blog>(args(&url, &revoke)).await, ExitCode::SUCCESS);
    assert_eq!(caravel_admin::permissions::describe(&db, "carol").await.unwrap().1.len(), 1);

    let log = audit_log::Entity::find().all(&db).await.unwrap();
    let events: Vec<_> = log.iter().map(|e| (e.event.as_str(), e.username.as_str())).collect();
    assert_eq!(events, [("permission_granted", "cli"), ("permission_revoked", "cli")]);
    assert!(log[0].detail.as_deref().unwrap().contains("carol"));
}

#[tokio::test]
async fn group_commands_work_and_are_audited() {
    use caravel_admin::{audit::entity as audit_log, auth};
    use sea_orm::EntityTrait;

    let t = TestDatabase::new().await;
    let url = t.url.clone();
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    let db = caravel_orm::connect(&url).await.unwrap();
    auth::create_user(&db, "carol", "a long enough password", false, false).await.unwrap();

    // Hostile and duplicate group names are rejected.
    for bad in [
        ["creategroup", "--name", "Bad Name"],
        ["creategroup", "--name", ""],
        ["creategroup", "--name", &"x".repeat(101)],
    ] {
        assert_eq!(run_with::<Blog>(args(&url, &bad)).await, ExitCode::FAILURE, "{bad:?}");
    }
    assert_eq!(run_with::<Blog>(args(&url, &["creategroup", "--name", "editors"])).await, ExitCode::SUCCESS);
    assert_eq!(
        run_with::<Blog>(args(&url, &["creategroup", "--name", "editors"])).await,
        ExitCode::FAILURE,
        "duplicate"
    );
    // Membership and grants against unknown groups/users fail.
    assert_eq!(
        run_with::<Blog>(args(&url, &["addgroup", "--username", "carol", "--group", "ghost"])).await,
        ExitCode::FAILURE
    );
    assert_eq!(
        run_with::<Blog>(args(&url, &["addgroup", "--username", "nobody", "--group", "editors"])).await,
        ExitCode::FAILURE
    );
    assert_eq!(
        run_with::<Blog>(args(
            &url,
            &["groupgrant", "--group", "ghost", "--model", "posts", "--actions", "view"]
        ))
        .await,
        ExitCode::FAILURE
    );
    // An unregistered model is rejected, not silently stored.
    assert_eq!(
        run_with::<Blog>(args(
            &url,
            &["groupgrant", "--group", "editors", "--model", "ghost", "--actions", "view"]
        ))
        .await,
        ExitCode::FAILURE
    );
    assert_eq!(
        run_with::<Blog>(args(
            &url,
            &["groupgrant", "--group", "editors", "--model", "posts", "--actions", "view,destroy"]
        ))
        .await,
        ExitCode::FAILURE
    );

    assert_eq!(
        run_with::<Blog>(args(
            &url,
            &["groupgrant", "--group", "editors", "--model", "posts", "--actions", "all"]
        ))
        .await,
        ExitCode::SUCCESS
    );
    assert_eq!(
        run_with::<Blog>(args(&url, &["addgroup", "--username", "carol", "--group", "editors"])).await,
        ExitCode::SUCCESS
    );
    // Idempotent membership: no duplicate, no second audit entry.
    assert_eq!(
        run_with::<Blog>(args(&url, &["addgroup", "--username", "carol", "--group", "editors"])).await,
        ExitCode::SUCCESS
    );

    let (_, grants) = caravel_admin::permissions::describe(&db, "carol").await.unwrap();
    assert_eq!(grants.len(), 4, "all actions via the group");
    assert!(grants.iter().all(|(_, _, via)| via.as_deref() == Some("editors")));
    assert_eq!(
        run_with::<Blog>(args(&url, &["permissions", "--username", "carol"])).await,
        ExitCode::SUCCESS
    );

    // Revoking one action and leaving the group both take effect.
    assert_eq!(
        run_with::<Blog>(args(
            &url,
            &["grouprevoke", "--group", "editors", "--model", "posts", "--actions", "delete"]
        ))
        .await,
        ExitCode::SUCCESS
    );
    assert_eq!(caravel_admin::permissions::describe(&db, "carol").await.unwrap().1.len(), 3);
    assert_eq!(
        run_with::<Blog>(args(&url, &["removegroup", "--username", "carol", "--group", "editors"])).await,
        ExitCode::SUCCESS
    );
    assert_eq!(
        run_with::<Blog>(args(&url, &["removegroup", "--username", "carol", "--group", "editors"])).await,
        ExitCode::SUCCESS,
        "idempotent"
    );
    assert!(caravel_admin::permissions::describe(&db, "carol").await.unwrap().1.is_empty());

    // Deleting the group removes its grant rows too.
    assert_eq!(run_with::<Blog>(args(&url, &["deletegroup", "--name", "editors"])).await, ExitCode::SUCCESS);
    assert_eq!(run_with::<Blog>(args(&url, &["deletegroup", "--name", "editors"])).await, ExitCode::FAILURE);

    let log = audit_log::Entity::find().all(&db).await.unwrap();
    let events: Vec<_> = log.iter().map(|e| e.event.as_str()).collect();
    assert_eq!(
        events,
        [
            "group_created",
            "group_permission_granted",
            "group_joined",
            "group_permission_revoked",
            "group_left",
            "group_deleted",
        ]
    );
}

#[tokio::test]
async fn token_commands_work_and_are_audited() {
    use caravel_admin::{audit::entity as audit_log, auth, tokens};
    use sea_orm::{ActiveModelTrait, ActiveValue, ColumnTrait, EntityTrait, QueryFilter};

    let t = TestDatabase::new().await;
    let url = t.url.clone();
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    let db = caravel_orm::connect(&url).await.unwrap();
    auth::create_user(&db, "carol", "a long enough password", false, false).await.unwrap();
    let carol_id = auth::user::Entity::find()
        .filter(auth::user::Column::Username.eq("carol"))
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .id;

    // The secret is printed exactly once, so its output must be captured: run the
    // real binary as a subprocess (the in-process `run_with` prints to the test's stdout).
    let cli = |subcommand: &[&str]| -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_blog"))
            .args(["--database-url", &url])
            .args(subcommand)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap()
    };
    let ok = |subcommand: &[&str]| {
        assert!(cli(subcommand).status.success(), "{subcommand:?}");
    };

    // Hostile and out-of-range input is rejected, not silently stored.
    let long_name = "x".repeat(101);
    let bad: [&[&str]; 7] = [
        &["createtoken", "--username", "nobody"][..],
        &["createtoken", "--username", "carol", "--name", ""][..],
        &["createtoken", "--username", "carol", "--name", &long_name][..],
        &["createtoken", "--username", "carol", "--ttl", "0"][..],
        &["createtoken", "--username", "carol", "--ttl", "315360001"][..],
        &["revoketoken", "--id", "999"][..],
        &["tokens", "--username", "nobody"][..],
    ];
    for b in bad {
        assert!(!cli(b).status.success(), "{b:?}");
    }

    // Creation prints the secret exactly once; the printed secret is the
    // credential (the row stores only its hash).
    let out = cli(&["createtoken", "--username", "carol"]);
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    let presented = stdout
        .lines()
        .find_map(|l| l.strip_prefix("Secret (shown once; it is never stored): ").map(str::trim))
        .expect("createtoken prints the secret");
    assert!(presented.starts_with("cv_"));
    assert_eq!(stdout.matches(presented).count(), 1, "shown exactly once");
    // The presented form is `cv_<8-char prefix>_<secret>`; the stored hash covers
    // the secret portion (the same positional split the authenticator applies).
    let secret = &presented[12..];
    assert_eq!(secret.len(), 43, "32 bytes, base64url without padding");
    let rows = tokens::list_tokens(&db).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(auth::hash_token(secret), rows[0].token_hash);
    assert_eq!(rows[0].user_id, carol_id);
    assert_eq!(rows[0].name, "cli", "the default name");
    assert_eq!(
        rows[0].expires_at - rows[0].created_at,
        tokens::DEFAULT_TTL_SECS,
        "the default TTL is 90 days"
    );
    assert!(rows[0].revoked_at.is_none());

    // A custom name and TTL are honoured.
    ok(&["createtoken", "--username", "carol", "--name", "second", "--ttl", "60"]);
    let rows = tokens::list_tokens(&db).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].name, "second");
    assert_eq!(rows[1].expires_at - rows[1].created_at, 60);

    // Listing shows the lifecycle — and never a secret.
    let stdout = String::from_utf8(cli(&["tokens", "--username", "carol"]).stdout).unwrap();
    assert!(stdout.contains("carol"));
    assert!(stdout.contains("active"));
    assert!(!stdout.contains(secret), "the list never prints a secret");
    ok(&["tokens"]);

    // Revocation is idempotent: the second call keeps the original `revoked_at`
    // and adds no second audit row.
    ok(&["revoketoken", "--id", "1"]);
    let revoked_once = tokens::list_tokens(&db).await.unwrap();
    assert!(revoked_once[0].revoked_at.is_some());
    assert!(revoked_once[1].revoked_at.is_none(), "only the addressed token");
    ok(&["revoketoken", "--id", "1"]);
    let revoked_twice = tokens::list_tokens(&db).await.unwrap();
    assert_eq!(revoked_once[0].revoked_at, revoked_twice[0].revoked_at);

    // An inactive owner's tokens are rejected on every request, so issuance refuses too.
    let mut inactive: auth::user::ActiveModel = auth::user::Entity::find()
        .filter(auth::user::Column::Username.eq("carol"))
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .into();
    inactive.is_active = ActiveValue::Set(false);
    inactive.update(&db).await.unwrap();
    assert!(!cli(&["createtoken", "--username", "carol"]).status.success());

    let log = audit_log::Entity::find().all(&db).await.unwrap();
    let events: Vec<_> = log.iter().map(|e| (e.event.as_str(), e.username.as_str())).collect();
    assert_eq!(events, [("token_created", "cli"), ("token_created", "cli"), ("token_revoked", "cli")]);
    // The detail mirrors the admin API's shape: the token's identity, never its secret.
    assert!(log[0].detail.as_deref().unwrap().contains(&format!("\"user_id\":{carol_id}")));
    assert!(!log.iter().any(|e| e.detail.as_deref().is_some_and(|d| d.contains(secret))));
}

#[tokio::test]
async fn resetpassword_prints_the_token_once_and_supersedes() {
    use caravel_admin::{audit::entity as audit_log, auth, resets};
    use sea_orm::{ActiveModelTrait, ActiveValue, ColumnTrait, EntityTrait, QueryFilter};

    let t = TestDatabase::new().await;
    let url = t.url.clone();
    assert_eq!(run_with::<Blog>(args(&url, &["migrate"])).await, ExitCode::SUCCESS);
    let db = caravel_orm::connect(&url).await.unwrap();
    auth::create_user(&db, "carol", "a long enough password", false, false).await.unwrap();
    let carol_id = auth::user::Entity::find()
        .filter(auth::user::Column::Username.eq("carol"))
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .id;

    // The token is printed exactly once, so its output must be captured: run the
    // real binary as a subprocess (the in-process `run_with` prints to the test's stdout).
    let cli = |subcommand: &[&str]| -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_blog"))
            .args(["--database-url", &url])
            .args(subcommand)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap()
    };

    // Unknown and inactive owners are refused, not silently accepted.
    assert!(!cli(&["resetpassword", "--username", "nobody"]).status.success());

    // Creation prints the presented token exactly once; the database stores only
    // its hash, and issuance is audited under the `cli` actor.
    let out = cli(&["resetpassword", "--username", "carol"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8(out.stdout).unwrap();
    let presented = stdout
        .lines()
        .find_map(|l| l.strip_prefix("Token (shown once; it is never stored): ").map(str::trim))
        .expect("resetpassword prints the token");
    assert!(presented.starts_with("cr_"));
    assert_eq!(stdout.matches(presented).count(), 1, "shown exactly once");

    let rows = resets::Entity::find().filter(resets::Column::UserId.eq(carol_id)).all(&db).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].token_hash, auth::hash_token(presented), "only the hash is stored");
    assert_eq!(rows[0].expires_at - rows[0].created_at, resets::RESET_TTL_SECS, "the window is server-set");
    assert!(rows[0].used_at.is_none());

    // Issuance supersedes: a second call leaves exactly one outstanding row,
    // and the first presented token no longer matches what is stored.
    let out2 = cli(&["resetpassword", "--username", "carol"]);
    assert!(out2.status.success());
    let rows = resets::Entity::find().filter(resets::Column::UserId.eq(carol_id)).all(&db).await.unwrap();
    assert_eq!(rows.len(), 1, "issuance supersedes, it does not accumulate");
    assert_ne!(rows[0].token_hash, auth::hash_token(presented), "the old token is no longer redeemable");

    // An inactive owner is refused (the admin API applies the same rule).
    let mut inactive: auth::user::ActiveModel = auth::user::Entity::find()
        .filter(auth::user::Column::Username.eq("carol"))
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .into();
    inactive.is_active = ActiveValue::Set(false);
    inactive.update(&db).await.unwrap();
    assert!(!cli(&["resetpassword", "--username", "carol"]).status.success());

    let log = audit_log::Entity::find().all(&db).await.unwrap();
    let events: Vec<_> = log.iter().map(|e| (e.event.as_str(), e.username.as_str())).collect();
    assert_eq!(events, [("reset_token_created", "cli"), ("reset_token_created", "cli")]);
    assert!(!log.iter().any(|e| e.detail.as_deref().is_some_and(|d| d.contains(presented))));
}

#[tokio::test]
async fn resettotp_lets_a_locked_out_last_superuser_back_in() {
    use caravel_admin::{audit::entity as audit_log, auth, totp};
    use sea_orm::{ActiveModelTrait, EntityTrait};

    let t = TestDatabase::new().await;
    let reset = |name: &'static str| run_with::<Blog>(args(&t.url, &["resettotp", "--username", name]));
    assert_eq!(run_with::<Blog>(args(&t.url, &["migrate"])).await, ExitCode::SUCCESS);
    let db = caravel_orm::connect(&t.url).await.unwrap();
    auth::create_admin_user(&db, "root", "a long enough password").await.unwrap();
    let id = auth::user::Entity::find().one(&db).await.unwrap().unwrap().id;

    assert_eq!(reset("nobody").await, ExitCode::FAILURE);
    assert_eq!(reset("root").await, ExitCode::FAILURE, "nothing to remove");
    let pending = totp::begin_enrolment(&db, id).await.unwrap().unwrap();
    assert_eq!(reset("root").await, ExitCode::FAILURE, "not enabled yet");
    totp::activate(&db, &pending, 1).await.unwrap().unwrap();
    auth::session::ActiveModel {
        token_hash: sea_orm::ActiveValue::Set("h".into()),
        user_id: sea_orm::ActiveValue::Set(id),
        csrf_token: sea_orm::ActiveValue::Set("c".into()),
        created_at: sea_orm::ActiveValue::Set(0),
        last_seen_at: sea_orm::ActiveValue::Set(auth::now()),
        expires_at: sea_orm::ActiveValue::Set(auth::now() + 60),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();

    assert_eq!(reset("root").await, ExitCode::SUCCESS);
    assert!(totp::find(&db, id).await.unwrap().is_none());
    assert_eq!(totp::unused_recovery_codes(&db, id).await.unwrap(), 0);
    assert!(auth::session::Entity::find().one(&db).await.unwrap().is_none(), "signed out everywhere");
    let log = audit_log::Entity::find().all(&db).await.unwrap();
    let events: Vec<_> = log.iter().map(|e| (e.event.as_str(), e.username.as_str())).collect();
    assert_eq!(events, [("totp_reset", "cli")]);
}

#[tokio::test]
async fn runserver_rejects_a_malformed_redis_url_at_startup() {
    let t = TestDatabase::new().await;
    assert_eq!(run_with::<Blog>(args(&t.url, &["migrate"])).await, ExitCode::SUCCESS);
    let code = run_with::<Blog>(args(
        &t.url,
        &["runserver", "--addr", "127.0.0.1:18996", "--redis-url", "not a url"],
    ))
    .await;
    assert_eq!(code, ExitCode::FAILURE);
}

#[tokio::test]
async fn worker_refuses_a_malformed_redis_url_and_pending_migrations() {
    let t = TestDatabase::new().await;
    // Not migrated yet: refuse.
    let code = run_with::<Blog>(args(&t.url, &["worker", "--redis-url", "redis://127.0.0.1:6379/0"])).await;
    assert_eq!(code, ExitCode::FAILURE, "pending migrations");
    assert_eq!(run_with::<Blog>(args(&t.url, &["migrate"])).await, ExitCode::SUCCESS);
    let code = run_with::<Blog>(args(&t.url, &["worker", "--redis-url", "not a url"])).await;
    assert_eq!(code, ExitCode::FAILURE, "malformed URL");
    // And without any Redis URL at all (clap requires it).
    let code = run_with::<Blog>(args(&t.url, &["worker"])).await;
    assert_ne!(code, ExitCode::SUCCESS);
}

#[tokio::test]
async fn openapi_export_is_offline_and_matches_the_served_document() {
    let dir = tempfile::tempdir().unwrap();
    let db_file = dir.path().join("never-created.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", db_file.display()).replace('\\', "/");
    let out = dir.path().join("openapi.json");
    let code = run_with::<Blog>(args(&url, &["openapi", "export", "--output", out.to_str().unwrap()])).await;
    assert_eq!(code, ExitCode::SUCCESS);
    assert!(!db_file.exists(), "exporting the document must not touch or create the database");

    let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(doc["info"]["title"], "Blog API");
    for path in ["/api/v1/posts", "/api/v1/posts/{id}", "/api/v1/posts/{id}/publish", "/api/v1/blog/summary"]
    {
        assert!(doc["paths"][path].is_object(), "{path}");
    }
    // The exported file is the document the running server serves.
    let site = <blog::Blog as caravel_cli::Project>::admin_site(
        sea_orm::DatabaseConnection::default(),
        caravel_admin::AdminConfig::default(),
    );
    let media = std::sync::Arc::new(caravel_http::media::LocalStorage::new("media"));
    let served = serde_json::to_value(&*blog::rest_api(&site, Default::default(), media).openapi).unwrap();
    assert_eq!(doc, served);
}

/// The real binary in `dir`, with these variables and none of the caller's `BLOG_*`.
fn blog_in(dir: &std::path::Path, vars: &[(&str, &str)], rest: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_blog"));
    for (name, _) in std::env::vars_os().filter(|(n, _)| n.to_string_lossy().starts_with("BLOG_")) {
        command.env_remove(name);
    }
    command
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "info,sqlx=warn")
        .envs(vars.iter().copied())
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

#[test]
fn bad_settings_stop_the_serving_commands_with_a_readable_message() {
    let dir = tempfile::tempdir().unwrap();
    let db = ["--database-url", "sqlite://never-created.sqlite3?mode=rwc"];
    let serve = [&db[..], &["runserver", "--addr", "127.0.0.1:0"]].concat();
    let work = [&db[..], &["worker", "--redis-url", "redis://127.0.0.1:1/"]].concat();
    for command in [&serve, &work] {
        let vars = [("BLOG_API_DOCS", "hunter2-planted"), ("BLOG_API_DOC", "hunter2-planted")];
        let out = blog_in(dir.path(), &vars, command).output().unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(1), "{stderr}");
        assert_eq!(
            stderr,
            "error: invalid settings (2 problems)\n  \
             - api_doc: unknown setting; expected one of `api_docs`, `reload_templates`, `media_dir`, `public_url`, `smtp` \
             (environment variable BLOG_API_DOC)\n  \
             - api_docs: expected one of `off`, `public`, `authenticated`, `admin` \
             (environment variable BLOG_API_DOCS)\n"
        );
        assert!(!String::from_utf8_lossy(&out.stdout).contains("hunter2"));
    }

    let out = blog_in(dir.path(), &[("BLOG_SETTINGS_FILE", "absent.toml")], &serve).output().unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        !out.status.success() && stderr.contains("the settings file does not exist (absent.toml)"),
        "{stderr}"
    );

    std::fs::write(dir.path().join("blog.toml"), "api_docs = hunter2-planted\n").unwrap();
    let out = blog_in(dir.path(), &[], &serve).output().unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success() && stderr.contains("(blog.toml line 1)"), "{stderr}");
    assert!(!stderr.contains("hunter2"), "{stderr}");

    assert!(!dir.path().join("never-created.sqlite3").exists(), "settings are checked before the database");
}

/// `setemail`, and `--email` when an account is created: checked, unique, audited, and never half done.
#[tokio::test]
async fn setemail_sets_replaces_and_removes_an_address() {
    let t = TestDatabase::new().await;
    assert_eq!(run_with::<Blog>(args(&t.url, &["migrate"])).await, ExitCode::SUCCESS);
    let cli = |rest: &[&str]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_blog"))
            .env("DATABASE_URL", &t.url)
            .args(rest)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Commands that fail before they ask for a password have closed it.
        let _ = child.stdin.take().unwrap().write_all(b"correct horse battery\n");
        let out = child.wait_with_output().unwrap();
        (out.status.success(), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    };
    assert!(cli(&["createsuperuser", "--username", "root", "--email", "Root@Example.com"]).0);
    assert!(cli(&["createuser", "--username", "carol"]).0);

    let (ok, _, err) = cli(&["createuser", "--username", "dave", "--email", "root@example.com"]);
    assert!(!ok && err.contains("another account has that email address"), "{err}");
    let (ok, _, err) = cli(&["createuser", "--username", "dave", "--email", "nonsense"]);
    assert!(!ok && err.contains("enter a valid email address"), "{err}");
    use sea_orm::EntityTrait;
    let users = caravel_admin::auth::user::Entity::find().all(&t.db).await.unwrap();
    let mut found: Vec<_> = users.iter().map(|u| (u.username.as_str(), u.email.as_deref())).collect();
    found.sort();
    assert_eq!(found, [("carol", None), ("root", Some("root@example.com"))], "dave was not created");

    let (ok, out, _) = cli(&["setemail", "--username", "carol", "--email", "Carol@example.com"]);
    assert!(ok && out.contains("Email address of 'carol' set to carol@example.com."), "{out}");
    let (ok, out, _) = cli(&["setemail", "--username", "carol", "--clear"]);
    assert!(ok && out.contains("Email address of 'carol' removed."), "{out}");
    for wrong in [
        &["setemail", "--username", "carol"][..],
        &["setemail", "--username", "carol", "--clear", "--email", "c@example.com"],
        &["setemail", "--username", "nobody", "--clear"],
        &["setemail", "--username", "carol", "--email", "root@example.com"],
    ] {
        assert!(!cli(wrong).0, "{wrong:?}");
    }
    let changes = caravel_admin::audit::entity::Entity::find().all(&t.db).await.unwrap();
    assert_eq!(changes.iter().filter(|e| e.event == "email_changed").count(), 2);
}

/// Mail settings are complete and safe, or the server does not start.
#[test]
fn mail_settings_are_checked_together() {
    let load = |vars: &[(&str, &str)]| {
        blog::settings::BlogSettings::loader()
            .environment(vars.iter().copied())
            .load_with(blog::settings::BlogSettings::check)
            .map(|s| s.reset_mail().unwrap().is_some())
            .map_err(|e| e.to_string())
    };
    let url = ("BLOG_PUBLIC_URL", "https://blog.example.com");
    let (host, from) = (("BLOG_SMTP__HOST", "mail.example.com"), ("BLOG_SMTP__FROM", "blog@example.com"));
    let password = ("BLOG_SMTP__PASSWORD", "hunter2-planted");
    assert_eq!(load(&[]), Ok(false));
    assert_eq!(load(&[url]), Ok(false));
    assert_eq!(load(&[url, host, from]), Ok(true));
    assert_eq!(load(&[url, host, from, password, ("BLOG_SMTP__USERNAME", "blog")]), Ok(true));
    for (vars, reason) in [
        (&[host, from][..], "public_url"),
        (&[("BLOG_PUBLIC_URL", "http://blog.example.com"), host, from], "https"),
        (&[url, host], "from"),
        (&[url, host, ("BLOG_SMTP__FROM", "nonsense")], "from"),
        (&[url, host, from, password], "both username and password"),
        // Plain text over the network.
        (&[url, host, from, ("BLOG_SMTP__SECURITY", "plaintext")], "loopback"),
    ] {
        let error = load(vars).unwrap_err();
        assert!(error.contains(reason) && !error.contains("hunter2"), "{reason}: {error}");
    }
}

/// `blog.toml` and then the environment decide what the running server does.
#[tokio::test]
async fn runserver_uses_the_loaded_settings() {
    use std::io::{BufRead, BufReader, Read};
    let t = TestDatabase::new().await;
    assert_eq!(run_with::<Blog>(args(&t.url, &["migrate"])).await, ExitCode::SUCCESS);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("blog.toml"), "api_docs = 'off'\n").unwrap();
    let status_of_document = |vars: &[(&str, &str)]| {
        let command = ["--database-url", &t.url, "runserver", "--addr", "127.0.0.1:0"];
        let mut child = blog_in(dir.path(), vars, &command).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok);
        let address = lines.find_map(|l| Some(l.split_once("address=")?.1.trim().to_owned()));
        let response = address.as_ref().map(|address| {
            let mut stream = std::net::TcpStream::connect(address).unwrap();
            write!(stream, "GET /openapi.json HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n")
                .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        });
        child.kill().unwrap();
        let out = child.wait_with_output().unwrap();
        let response = response.unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(&out.stderr)));
        response.split(' ').nth(1).unwrap().to_owned()
    };
    assert_eq!(status_of_document(&[]), "404", "off in the file");
    assert_eq!(status_of_document(&[("BLOG_API_DOCS", "public")]), "200", "the variable wins");
    assert_eq!(status_of_document(&[("BLOG_API_DOCS", "authenticated")]), "401");
}
