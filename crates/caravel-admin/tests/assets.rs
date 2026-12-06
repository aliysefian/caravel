//! The admin UI must be embedded in the binary and served correctly.
//! Requires `npm run build` in `frontend/` (CI does this before `cargo test`).

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use caravel_admin::{AdminConfig, AdminSite, Assets};
use http_body_util::BodyExt;
use tower::ServiceExt;

async fn app() -> axum::Router {
    let db = caravel_orm::connect("sqlite::memory:").await.unwrap();
    AdminSite::new(db, AdminConfig::default()).router()
}

async fn get(uri: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let res = app().await.oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap();
    let (p, b) = res.into_parts();
    (p.status, p.headers, b.collect().await.unwrap().to_bytes().to_vec())
}

#[test]
fn index_is_embedded() {
    assert!(
        Assets::get("index.html").is_some(),
        "frontend/dist/index.html is not embedded: run `npm ci && npm run build` in crates/caravel-admin/frontend, then rebuild"
    );
}

#[tokio::test]
async fn serves_index_with_html_type_and_security_headers() {
    let (status, h, body) = get("/admin/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(h[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
    assert_eq!(h[header::CACHE_CONTROL], "no-cache");
    assert!(h.contains_key("content-security-policy"));
    let html = String::from_utf8(body).unwrap();
    assert!(html.contains("<div id=\"root\">"), "{html}");
}

#[tokio::test]
async fn every_embedded_file_is_served_with_a_mime_type() {
    let names: Vec<_> = Assets::iter().collect();
    assert!(names.iter().any(|n| n.ends_with(".js")) && names.iter().any(|n| n.ends_with(".css")));
    for name in names {
        let (status, h, body) = get(&format!("/admin/{name}")).await;
        assert_eq!(status, StatusCode::OK, "{name}");
        assert!(!body.is_empty(), "{name}");
        let ct = h[header::CONTENT_TYPE].to_str().unwrap().to_owned();
        if name.ends_with(".js") {
            assert!(ct.contains("javascript"), "{name}: {ct}");
        } else if name.ends_with(".css") {
            assert!(ct.starts_with("text/css"), "{name}: {ct}");
        }
        if name.starts_with("assets/") {
            assert!(h[header::CACHE_CONTROL].to_str().unwrap().contains("immutable"), "{name}");
        }
    }
}

#[tokio::test]
async fn index_references_only_embedded_assets() {
    let (_, _, body) = get("/admin/").await;
    let html = String::from_utf8(body).unwrap();
    let mut refs = 0;
    for part in html.split('"') {
        if let Some(path) = part.strip_prefix("/admin/").filter(|p| p.starts_with("assets/")) {
            refs += 1;
            assert!(Assets::get(path).is_some(), "index.html references missing {path}");
        }
    }
    assert!(refs >= 2, "expected a JS and a CSS bundle reference in {html}");
}

#[tokio::test]
async fn spa_routes_fall_back_to_index_but_missing_files_404() {
    let (s, _, index) = get("/admin/").await;
    assert_eq!(s, StatusCode::OK);
    for route in ["/admin/posts", "/admin/posts/1/edit"] {
        let (s, _, b) = get(route).await;
        assert_eq!((s, &b), (StatusCode::OK, &index), "{route}");
    }
    for missing in [
        "/admin/assets/nope.js",
        "/admin/nope.css",
        "/admin/..%2f..%2fCargo.toml",
        "/admin/assets/../../Cargo.toml",
    ] {
        let (s, _, b) = get(missing).await;
        assert!(
            s == StatusCode::NOT_FOUND || b == index,
            "{missing} -> {s} must not expose files outside the bundle"
        );
        assert!(!String::from_utf8_lossy(&b).contains("[package]"), "{missing}");
    }
}

#[tokio::test]
async fn redirects_bare_admin_to_trailing_slash() {
    let res = app().await.oneshot(Request::get("/admin").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(res.headers()[header::LOCATION], "/admin/");
}
