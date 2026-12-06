//! Slow: generates a project with `caravel new`, compiles it against this
//! checkout, and runs its `migrate`. Run with `cargo test -p caravel-cli -- --ignored`.

use std::path::Path;
use std::process::Command;

#[test]
#[ignore = "compiles a generated project; run explicitly (CI does)"]
fn generated_project_builds_and_migrates() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let tmp = tempfile::tempdir().unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_caravel"))
        .current_dir(tmp.path())
        .args(["new", "demo-site", "--framework-path"])
        .arg(&workspace)
        .status()
        .unwrap();
    assert!(status.success());

    let project = tmp.path().join("demo-site");
    // Share the workspace target dir so framework crates are not rebuilt.
    let target = workspace.join("target/scaffold-e2e");
    let build = Command::new("cargo")
        .current_dir(&project)
        .env("CARGO_TARGET_DIR", &target)
        .args(["build", "--quiet"])
        .status()
        .unwrap();
    assert!(build.success(), "generated project failed to compile");

    let bin = target.join("debug/demo-site");
    let db = format!("sqlite://{}?mode=rwc", tmp.path().join("demo.sqlite3").display());
    let migrate = Command::new(&bin).env("DATABASE_URL", &db).arg("migrate").output().unwrap();
    assert!(migrate.status.success(), "{}", String::from_utf8_lossy(&migrate.stderr));
    assert!(String::from_utf8_lossy(&migrate.stdout).contains("Applied 3 migration(s)"));

    // Public bind is refused here too.
    let refused = Command::new(&bin)
        .env("DATABASE_URL", &db)
        .args(["runserver", "--addr", "0.0.0.0:18997"])
        .output()
        .unwrap();
    assert!(!refused.status.success());
}
