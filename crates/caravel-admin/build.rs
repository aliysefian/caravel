//! Guards the embedded admin UI.
//!
//! The UI is built separately (`npm run build` in `frontend/`) and embedded by
//! `rust-embed` at compile time. A release binary without it would silently
//! ship a broken admin, so release builds fail unless `frontend/dist/index.html`
//! exists. Debug builds only warn, so `cargo check` works without Node.
//!
//! Set `CARAVEL_ALLOW_MISSING_ADMIN_UI=1` to bypass (e.g. API-only tooling).

use std::{env, fs, path::Path};

fn main() {
    let dist = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("frontend/dist");
    println!("cargo:rerun-if-changed=frontend/dist");
    println!("cargo:rerun-if-env-changed=CARAVEL_ALLOW_MISSING_ADMIN_UI");
    if dist.join("index.html").is_file() {
        return;
    }
    let release = env::var("PROFILE").is_ok_and(|p| p == "release");
    let bypass = env::var("CARAVEL_ALLOW_MISSING_ADMIN_UI").is_ok_and(|v| v == "1");
    if release && !bypass {
        panic!(
            "frontend/dist/index.html is missing. Build the admin UI first: \
             `cd crates/caravel-admin/frontend && npm ci && npm run build` \
             (or set CARAVEL_ALLOW_MISSING_ADMIN_UI=1 to build without it)."
        );
    }
    // rust-embed's derive requires the folder to exist, even when empty. Created
    // only on the non-failing path so a refused release build leaves no trace.
    fs::create_dir_all(&dist).expect("create frontend/dist");
    println!("cargo:warning=admin UI not built (frontend/dist/index.html missing); /admin will return 503");
}
