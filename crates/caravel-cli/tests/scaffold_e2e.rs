//! Slow: generates a project with `caravel new`, adds an app with `caravel startapp`, applies the printed
//! wiring edits, compiles it against this checkout, runs its own test, migrates, serves it, calls the generated REST API,
//! opens the public page, and lets `runserver --reload` pick up an edit.
//! Run with `cargo test -p caravel-cli -- --ignored` (needs `curl`).

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn run(cmd: &mut Command) -> std::process::Output {
    cmd.output().unwrap()
}

#[test]
#[ignore = "compiles a generated project; run explicitly (CI does)"]
fn generated_project_builds_migrates_and_serves_rest() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let caravel = env!("CARGO_BIN_EXE_caravel");

    let out = run(Command::new(caravel)
        .current_dir(tmp.path())
        .args(["new", "demo-site", "--framework-path"])
        .arg(&workspace));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let project = tmp.path().join("demo-site");

    // `startapp` refuses to run outside a project and never overwrites.
    assert!(
        !run(Command::new(caravel).current_dir(tmp.path()).args(["startapp", "tickets"])).status.success()
    );
    let out =
        run(Command::new(caravel).current_dir(&project).args(["startapp", "tickets", "--model", "Ticket"]));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let printed = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(printed.contains("startapp:mod") && printed.contains("tickets::urls::router"), "{printed}");
    assert!(
        !run(Command::new(caravel).current_dir(&project).args(["startapp", "tickets"])).status.success(),
        "no overwrite"
    );
    for f in ["models", "serializers", "views", "urls", "permissions", "services", "admin", "migration"] {
        assert!(project.join(format!("src/tickets/{f}.rs")).is_file(), "{f}.rs");
    }

    // Apply exactly the edits the command printed.
    let edit = |file: &str, marker: &str, code: &str| {
        let path = project.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(marker), "{file} lacks {marker}");
        std::fs::write(path, text.replacen(marker, code, 1)).unwrap();
    };
    edit("src/lib.rs", "// startapp:mod", "pub mod tickets;");
    edit(
        "src/migrator.rs",
        "// startapp:migration",
        "m.push(Box::new(crate::tickets::migration::Migration));",
    );
    edit(
        "src/lib.rs",
        "// startapp:admin",
        "let site = tickets::admin::register(site, db.clone()).expect(\"unique slugs\");",
    );
    edit("src/lib.rs", "// startapp:rest", ".merge(tickets::urls::router(db.clone()))");

    // Share the workspace target dir so framework crates are not rebuilt.
    let target = workspace.join("target/scaffold-e2e");
    let build = Command::new("cargo")
        .current_dir(&project)
        .env("CARGO_TARGET_DIR", &target)
        .args(["build", "--quiet"])
        .status()
        .unwrap();
    assert!(build.success(), "generated project failed to compile");
    let own = run(Command::new("cargo")
        .current_dir(&project)
        .env("CARGO_TARGET_DIR", &target)
        .args(["test", "--quiet"]));
    let printed = String::from_utf8_lossy(&own.stdout).to_string();
    assert!(own.status.success(), "{printed}{}", String::from_utf8_lossy(&own.stderr));
    assert!(printed.contains("1 passed"), "{printed}");

    let bin = target.join("debug/demo-site");
    let db = format!("sqlite://{}?mode=rwc", tmp.path().join("demo.sqlite3").display()).replace('\\', "/");
    let migrate = Command::new(&bin).env("DATABASE_URL", &db).arg("migrate").output().unwrap();
    assert!(migrate.status.success(), "{}", String::from_utf8_lossy(&migrate.stderr));
    assert!(
        String::from_utf8_lossy(&migrate.stdout).contains("Applied 10 migration(s)"),
        "{}",
        String::from_utf8_lossy(&migrate.stdout)
    );

    // Public bind is refused here too.
    let refused = Command::new(&bin)
        .env("DATABASE_URL", &db)
        .args(["runserver", "--addr", "0.0.0.0:18997"])
        .output()
        .unwrap();
    assert!(!refused.status.success());

    // The exported document needs no database and describes the generated app.
    let export = Command::new(&bin)
        .env("DATABASE_URL", "sqlite:///nonexistent/dir/x.sqlite3")
        .args(["openapi", "export"])
        .output()
        .unwrap();
    assert!(export.status.success(), "{}", String::from_utf8_lossy(&export.stderr));
    let doc: serde_json::Value = serde_json::from_slice(&export.stdout).unwrap();
    assert!(doc["paths"]["/api/v1/tickets/{id}"]["patch"].is_object());

    // Serve it and use the generated REST API with a real session.
    let mut su = Command::new(&bin)
        .env("DATABASE_URL", &db)
        .args(["createsuperuser", "--username", "root"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    su.stdin.take().unwrap().write_all(b"correct horse battery\n").unwrap();
    assert!(su.wait().unwrap().success());
    let addr = "127.0.0.1:18996";
    let mut server = Command::new(&bin)
        .env("DATABASE_URL", &db)
        .args(["runserver", "--addr", addr])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let result = std::panic::catch_unwind(|| {
        let base = format!("http://{addr}");
        let curl = |args: &[&str]| -> String {
            let o = Command::new("curl").args(["-sS", "-m", "10"]).args(args).output().unwrap();
            String::from_utf8_lossy(&o.stdout).to_string()
        };
        for _ in 0..50 {
            if curl(&["-o", "/dev/null", "-w", "%{http_code}", &format!("{base}/api/v1/tickets")]) == "401" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let jar = tmp.path().join("jar.txt");
        let login = curl(&[
            "-c",
            jar.to_str().unwrap(),
            "-H",
            "content-type: application/json",
            "-d",
            r#"{"username":"root","password":"correct horse battery"}"#,
            &format!("{base}/admin/api/login"),
        ]);
        let csrf = serde_json::from_str::<serde_json::Value>(&login).unwrap()["csrf_token"]
            .as_str()
            .unwrap()
            .to_owned();
        let created = curl(&[
            "-b",
            jar.to_str().unwrap(),
            "-H",
            &format!("x-csrf-token: {csrf}"),
            "-H",
            "content-type: application/json",
            "-d",
            r#"{"title":"first ticket"}"#,
            &format!("{base}/api/v1/tickets"),
        ]);
        let created: serde_json::Value = serde_json::from_str(&created).unwrap();
        assert_eq!(created["title"], "first ticket", "{created}");
        let list = curl(&["-b", jar.to_str().unwrap(), &format!("{base}/api/v1/tickets")]);
        assert!(list.contains("first ticket") && list.contains("\"count\":1"), "{list}");
        // The same record is in the admin API.
        let admin = curl(&["-b", jar.to_str().unwrap(), &format!("{base}/admin/api/models/tickets/records")]);
        assert!(admin.contains("first ticket"), "{admin}");
        // Swagger UI is embedded.
        assert!(curl(&[&format!("{base}/docs/")]).contains("swagger-ui"));
        // The public page, signed in, and its stylesheet.
        let page = curl(&["-b", jar.to_str().unwrap(), &format!("{base}/")]);
        assert!(page.contains("<h1>demo-site</h1>") && page.contains("Signed in as root."), "{page}");
        let css = curl(&["-i", &format!("{base}{}", stylesheet(&page))]).to_lowercase();
        assert!(css.starts_with("http/1.1 200") && css.contains("max-age=31536000, immutable"), "{css}");
        assert!(css.contains("content-type: text/css") && css.contains("content-security-policy:"), "{css}");
    });
    let _ = server.kill();
    let _ = server.wait();
    result.unwrap();

    #[cfg(unix)]
    reload(&project, &target, &db);
}

fn stylesheet(page: &str) -> &str {
    let (_, link) = page.split_once("<link rel=\"stylesheet\" href=\"").expect("a stylesheet");
    link.split_once('"').unwrap().0
}

/// `caravel runserver --reload` with the generated project: settings, an edited template, a new static file.
#[cfg(unix)]
fn reload(project: &Path, target: &Path, db: &str) {
    let log = project.join("reload.log");
    let start = |addr: &str| {
        Command::new(env!("CARGO_BIN_EXE_caravel"))
            .current_dir(project)
            .env("CARGO_TARGET_DIR", target)
            .env("DATABASE_URL", db)
            .env("DEMO_SITE_TITLE", "From the environment")
            .args(["runserver", "--reload", "--addr", addr])
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap()
    };
    let output = || std::fs::read_to_string(&log).unwrap();
    let wait_until = |what: &str, done: &dyn Fn() -> bool| {
        let started = std::time::Instant::now();
        while !done() {
            assert!(started.elapsed().as_secs() < 180, "timed out waiting for {what}: {}", output());
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    };
    let stop = |mut watcher: std::process::Child| {
        assert!(Command::new("kill").arg(watcher.id().to_string()).status().unwrap().success());
        assert!(watcher.wait().unwrap().success(), "{}", output());
    };

    // The bind policy is the project's, and holds.
    let watcher = start("0.0.0.0:18997");
    wait_until("the refusal", &|| output().contains("the server stopped (exit status: 1)"));
    assert!(output().contains("non-loopback"), "{}", output());
    stop(watcher);

    let addr = "127.0.0.1:18995";
    let watcher = start(addr);
    let get = |path: &str| {
        let out = Command::new("curl").args(["-s", "-m", "10", &format!("http://{addr}{path}")]).output();
        String::from_utf8_lossy(&out.unwrap().stdout).to_string()
    };
    wait_until("the page", &|| get("/").contains("<h1>From the environment</h1>"));
    std::fs::write(project.join("static/new.css"), "h1 { color: teal }").unwrap();
    let template = project.join("templates/index.html");
    let text = std::fs::read_to_string(&template).unwrap();
    std::fs::write(&template, text.replace("site.css", "new.css").replace("<h1>", "<h1>Edited: ")).unwrap();
    wait_until("the edited page", &|| get("/").contains("<h1>Edited: From the environment</h1>"));
    assert_eq!(get(stylesheet(&get("/"))), "h1 { color: teal }");
    stop(watcher);
    std::net::TcpListener::bind(addr).expect("the server is gone");
}
