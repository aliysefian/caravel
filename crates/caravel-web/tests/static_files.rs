//! Static files through a router with the base layers, as an application mounts them.

mod common;

use axum::Router;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use caravel_http::apply_base_layers;
use caravel_web::rust_embed::RustEmbed;
use caravel_web::{StaticFileError, StaticFiles, Templates, Visitor};
use common::{Res, request, send, web};

const CSP: &str = "default-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; \
                   form-action 'self'; frame-ancestors 'none'";

#[derive(RustEmbed)]
#[crate_path = "caravel_web::rust_embed"]
#[folder = "tests/static/"]
struct Assets;

fn serve(files: &StaticFiles) -> Router {
    apply_base_layers(files.router())
}

fn files(list: &[(&'static str, &'static str)]) -> StaticFiles {
    StaticFiles::from_files(list.iter().map(|(name, body)| (*name, body.as_bytes()))).unwrap()
}

async fn fetch(app: &Router, uri: &str) -> Res {
    send(app, request("GET", uri, &[], "")).await
}

#[tokio::test]
async fn an_embedded_file_is_served_forever_under_the_hash_of_its_content() {
    let files = StaticFiles::embedded::<Assets>().unwrap();
    let app = serve(&files);
    let url = files.url("css/site.css").unwrap();
    // sha256sum tests/static/css/site.css
    assert_eq!(url, "/static/css/site.1ba847ff755e.css");
    let r = fetch(&app, &url).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body, "body { background: url(../dot.png) }\n");
    assert_eq!(r.headers[header::CONTENT_TYPE], "text/css; charset=utf-8");
    assert_eq!(r.headers[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
    assert_eq!(r.headers["x-content-type-options"], "nosniff");
    assert_eq!(r.headers["content-security-policy"], CSP);
    assert!(!r.headers.contains_key(header::CONTENT_DISPOSITION));

    let head = send(&app, request("HEAD", &url, &[], "")).await;
    assert_eq!((head.status, head.body.as_str()), (StatusCode::OK, ""));
    for h in [header::CONTENT_TYPE, header::CACHE_CONTROL, header::ETAG, header::CONTENT_LENGTH] {
        assert_eq!(head.headers[&h], r.headers[&h], "{h}");
    }

    // What `url(../dot.png)` in that stylesheet asks for: works, and is revalidated instead of kept.
    let r = fetch(&app, "/static/dot.png").await;
    assert_eq!((r.status, &r.headers[header::CONTENT_TYPE]), (StatusCode::OK, &"image/png".parse().unwrap()));
    assert_eq!(r.headers[header::CACHE_CONTROL], "no-cache");

    // Files nobody meant to publish.
    for name in [".private", "css/site.css~"] {
        assert!(Assets::get(name).is_some(), "{name} is in the folder");
        assert!(matches!(files.url(name), Err(StaticFileError::Unknown(n)) if n == name));
        assert_eq!(fetch(&app, &format!("/static/{name}")).await.status, StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn a_known_etag_is_a_304_with_the_same_caching() {
    let files = files(&[("a.css", "one")]);
    let app = serve(&files);
    for uri in [files.url("a.css").unwrap(), "/static/a.css".to_owned()] {
        let full = fetch(&app, &uri).await;
        let etag = full.headers[header::ETAG].to_str().unwrap().to_owned();
        for method in ["GET", "HEAD"] {
            for value in [etag.clone(), format!("W/{etag}"), format!("\"x\", {etag}"), "*".into()] {
                let r = send(&app, request(method, &uri, &[("if-none-match", &value)], "")).await;
                assert_eq!((r.status, r.body.as_str()), (StatusCode::NOT_MODIFIED, ""), "{value}");
                assert_eq!(r.headers[header::ETAG], etag);
                assert_eq!(r.headers[header::CACHE_CONTROL], full.headers[header::CACHE_CONTROL]);
            }
        }
        let r = send(&app, request("GET", &uri, &[("if-none-match", "\"other\"")], "")).await;
        assert_eq!((r.status, r.body.as_str()), (StatusCode::OK, "one"));
    }
}

#[tokio::test]
async fn unknown_names_stale_hashes_folders_and_every_spelling_of_a_traversal_are_404() {
    let files = StaticFiles::embedded::<Assets>().unwrap();
    let app = serve(&files);
    let url = files.url("css/site.css").unwrap();
    let hash = url.split('.').nth(1).unwrap();
    let stale = url.replace(hash, "0123456789ab");
    let upper = url.replace(hash, &hash.to_uppercase());
    assert_ne!(upper, url);
    for uri in [
        stale.as_str(),
        &upper,
        &url.replace(hash, &hash[..8]),
        &format!("/static/css/site.{hash}"),
        &format!("/static/css/site.{hash}.js"),
        &format!("/static/css/site.{hash}.{hash}.css"),
        &format!("/static/dot.{hash}.png"),
        &format!("/static/.{hash}.css"),
        "/static",
        "/static/",
        "/static/css",
        "/static/css/",
        "/static//css/site.css",
        "/static/nope.css",
        "/static/CSS/SITE.CSS",
        "/static/../static_files.rs",
        "/static/css/../dot.png",
        "/static/%2e%2e/static_files.rs",
        "/static/..%2fstatic_files.rs",
        "/static/%2e%2e%2f%2e%2e%2fCargo.toml",
        "/static/..%5cstatic_files.rs",
        "/static/%252e%252e%252fstatic_files.rs",
        "/static/..%c0%afstatic_files.rs",
        "/static/%2fetc%2fpasswd",
        "/static//etc/passwd",
        "/static/file:%2f%2f%2fetc%2fpasswd",
        "/static/css/site.css%00",
        "/static/css/site.css%00.png",
        "/static/%ff%fe",
    ] {
        let r = send(&app, request("GET", uri, &[("if-none-match", "*")], "")).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(r.headers[header::CACHE_CONTROL], "no-store", "{uri}");
        assert!(!r.body.contains("site.") && !r.body.contains("root:"), "{uri}: {}", r.body);
    }
}

#[tokio::test]
async fn other_methods_are_405() {
    let files = files(&[("a.css", "one")]);
    let app = serve(&files);
    for uri in [files.url("a.css").unwrap().as_str(), "/static/a.css", "/static/nope"] {
        for method in ["POST", "PUT", "PATCH", "DELETE", "OPTIONS", "PROPFIND"] {
            let r = send(&app, request(method, uri, &[], "")).await;
            assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {uri}");
            assert_eq!(r.headers[header::ALLOW], "GET,HEAD");
        }
    }
}

/// A script in an SVG or HTML file runs only if the browser opens the file as a page of this site. It downloads it.
#[tokio::test]
async fn files_that_could_run_scripts_are_downloads_and_the_policy_is_unchanged() {
    let hostile = "<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>";
    for (name, content_type) in [
        ("logo.svg", "image/svg+xml"),
        ("LOGO.SVG", "image/svg+xml"),
        ("a.html", "text/html; charset=utf-8"),
        ("a.htm", "text/html; charset=utf-8"),
        ("a.xml", "application/xml"),
        ("a.xhtml", "application/octet-stream"),
        ("a.svgz", "application/octet-stream"),
        ("a.shtml", "application/octet-stream"),
        ("a.html.unknown", "application/octet-stream"),
        ("README", "application/octet-stream"),
        ("svg", "application/octet-stream"),
        ("a.svg/file", "application/octet-stream"),
    ] {
        let files = files(&[(name, hostile)]);
        let app = serve(&files);
        for uri in [files.url(name).unwrap(), format!("/static/{name}")] {
            let r = fetch(&app, &uri).await;
            assert_eq!(r.status, StatusCode::OK, "{uri}");
            assert_eq!(r.headers[header::CONTENT_TYPE], content_type, "{uri}");
            assert_eq!(r.headers[header::CONTENT_DISPOSITION], "attachment", "{uri}");
            assert_eq!(r.headers["x-content-type-options"], "nosniff", "{uri}");
            assert_eq!(r.headers["content-security-policy"], CSP, "{uri}");
        }
    }
    for (name, content_type) in [
        ("a.js", "text/javascript; charset=utf-8"),
        ("a.mjs", "text/javascript; charset=utf-8"),
        ("a.min.css", "text/css; charset=utf-8"),
        ("a.txt", "text/plain; charset=utf-8"),
        ("a.json", "application/json"),
        ("a.woff2", "font/woff2"),
        ("a.JPG", "image/jpeg"),
    ] {
        let files = files(&[(name, hostile)]);
        let r = fetch(&serve(&files), &files.url(name).unwrap()).await;
        assert_eq!(r.headers[header::CONTENT_TYPE], content_type, "{name}");
        assert!(!r.headers.contains_key(header::CONTENT_DISPOSITION), "{name}");
    }
}

#[tokio::test]
async fn unusual_names_have_working_urls_and_clashes_are_startup_errors() {
    for name in
        ["LICENSE", "v1.2/LICENSE", "a b.css", "caf\u{e9}.css", "a%2e.css", "q?#\"'<>&.css", "x.0123456789ab"]
    {
        let files = files(&[(name, "x")]);
        let url = files.url(name).unwrap();
        assert!(url.bytes().all(|b| b.is_ascii_alphanumeric() || b"/.%-_~".contains(&b)), "{url}");
        let r = fetch(&serve(&files), &url).await;
        assert_eq!((r.status, r.body.as_str()), (StatusCode::OK, "x"), "{url}");
        assert!(r.headers[header::CACHE_CONTROL].to_str().unwrap().contains("immutable"), "{url}");
    }
    let hashed = files(&[("a.css", "x")]).url("a.css").unwrap().trim_start_matches("/static/").to_owned();
    let twice = [("a.css", b"x".as_slice()), ("a.css", b"y")];
    let clash = [("a.css", b"x".as_slice()), (String::leak(hashed), b"y")];
    for list in [twice, clash] {
        assert!(matches!(StaticFiles::from_files(list), Err(StaticFileError::Ambiguous(_))), "{list:?}");
    }
}

#[tokio::test]
async fn templates_link_to_the_hashed_name_and_fail_on_an_unknown_one() {
    async fn page(visitor: Visitor) -> impl IntoResponse {
        visitor.page("p.html").with("name", "a.css")
    }
    let files = files(&[("a.css", "x")]);
    let render = async |source: &'static str, with: bool| {
        let mut templates = Templates::from_sources([("p.html", source)]).unwrap();
        if with {
            templates = templates.with_static(&files);
        }
        send(&Router::new().route("/", get(page)).with_state(web(templates)), request("GET", "/", &[], ""))
            .await
    };
    let r = render("<link href=\"{{ static('a.css') }}\">{{ static(name) }}", true).await;
    let url = files.url("a.css").unwrap();
    assert_eq!((r.status, r.body), (StatusCode::OK, format!("<link href=\"{url}\">{url}")));

    for (source, with) in [
        ("{{ static('b.css') }}", true),
        ("{{ static('') }}", true),
        ("{{ static('../Cargo.toml') }}", true),
        ("{{ static() }}", true),
        ("{{ static(1) }}", true),
        ("{{ static('a.css') }}", false),
    ] {
        assert_eq!(render(source, with).await.status, StatusCode::INTERNAL_SERVER_ERROR, "{source}");
    }
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn reloading_reads_known_files_only_and_the_url_follows_the_content() {
    async fn page(visitor: Visitor) -> impl IntoResponse {
        visitor.page("p.html")
    }
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("static");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(dir.path().join("p.html"), "{{ static('a.css') }}").unwrap();
    std::fs::write(folder.join("new.css"), "NEW").unwrap();

    let embedded = files(&[("a.css", "embedded")]);
    let before = embedded.url("a.css").unwrap();
    assert!(
        matches!(embedded.clone().reload_from(&folder), Err(StaticFileError::Read { name, .. }) if name == "a.css")
    );
    std::fs::write(folder.join("a.css"), "first").unwrap();
    let files = embedded.reload_from(&folder).unwrap();
    let source = || Templates::from_sources([("p.html", "{{ static('a.css') }}")]).unwrap();
    // In either order.
    for templates in [
        source().with_static(&files).reload_from(dir.path()).unwrap(),
        source().reload_from(dir.path()).unwrap().with_static(&files),
    ] {
        std::fs::write(folder.join("a.css"), "first").unwrap();
        let app = Router::new().route("/", get(page)).with_state(web(templates)).merge(files.router());
        let first = fetch(&app, "/").await.body;
        assert_ne!(first, before);
        assert_eq!(fetch(&app, &first).await.body, "first");
        std::fs::write(folder.join("a.css"), "second").unwrap();
        let second = fetch(&app, "/").await.body;
        assert_ne!(second, first);
        assert_eq!(fetch(&app, &second).await.body, "second");
        assert_eq!(fetch(&app, "/static/a.css").await.body, "second");
        for gone in [&first, &before, "/static/new.css", "/static/../p.html", "/static/..%2fp.html"] {
            assert_eq!(fetch(&app, gone).await.status, StatusCode::NOT_FOUND, "{gone}");
        }
        std::fs::remove_file(folder.join("a.css")).unwrap();
        assert_eq!(fetch(&app, "/").await.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(fetch(&app, &second).await.status, StatusCode::NOT_FOUND);
    }
}

/// Runs only with `cargo test --release`.
#[cfg(not(debug_assertions))]
#[test]
fn a_release_build_cannot_read_static_files_from_disk() {
    let files = files(&[("a.css", "x")]);
    assert!(matches!(files.reload_from("tests/static"), Err(StaticFileError::ReloadUnavailable)));
}
