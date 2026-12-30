//! Nothing a visitor sent, no context value and no CSRF token reaches the log or an error page.
//!
//! A test binary of its own: every test here goes through [`logs_of`], which installs the process-wide subscriber
//! first. (Beside tests that run without a subscriber, `tracing` may cache a callsite as disabled.)

mod common;

use std::cell::RefCell;
use std::io::Write;
use std::sync::Once;

use axum::Router;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use caravel_http::apply_base_layers;
use caravel_web::{StaticFiles, Templates, Visitor};
use common::{ALICE, SECRET, app, post, render, request, send, web};

thread_local!(static LOG: RefCell<Vec<u8>> = const { RefCell::new(vec![]) });

struct Sink;

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        LOG.with_borrow_mut(|log| log.write(bytes))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Everything logged while `f` runs, at every level, in the default text format. `#[tokio::test]` stays on one thread.
async fn logs_of<F: Future>(f: F) -> (F::Output, String) {
    static SUBSCRIBER: Once = Once::new();
    SUBSCRIBER.call_once(|| {
        tracing_subscriber::fmt()
            .with_max_level(tracing_subscriber::filter::LevelFilter::TRACE)
            .with_ansi(false)
            .with_writer(|| Sink)
            .init();
    });
    LOG.take();
    let out = f.await;
    (out, String::from_utf8(LOG.take()).unwrap())
}

#[tokio::test]
async fn a_failed_render_is_a_generic_500_and_neither_page_nor_log_quotes_a_value() {
    let cookie = [("cookie", "user=alice")];
    for (source, line) in [
        ("fine\n{{ vlaue }}", 2),
        ("{% if vlaue %}{% endif %}", 1),
        ("{{ value.nested.deeper }}", 1),
        ("{{ value|int }}", 1),
        ("{{ value|nosuchfilter }}", 1),
        ("{{ value() }}", 1),
        ("{{ nosuchfunction(value, csrf_input) }}", 1),
        ("{{ csrf_input + 1 }}", 1),
        ("{% include value %}", 1),
        ("{% include \"../../../etc/passwd\" %}", 1),
        ("{% for x in value %}{{ x.y.z }}{% endfor %}", 1),
        // Prints every value in the context in stock MiniJinja.
        ("\n{{ debug() }}", 2),
        ("partial output {{ value }}{{ nope }}", 1),
    ] {
        let (r, log) = logs_of(render(source, &cookie)).await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{source}: {}", r.body);
        assert!(r.body.contains("<h1>Internal Server Error</h1>"), "{}", r.body);
        assert_eq!(r.headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
        assert!(r.headers.contains_key("content-security-policy"));
        assert!(log.contains("template failed to render") && log.contains("p.html"), "{source}: {log}");
        assert!(log.contains(&format!("line={line}")), "{source}: {log}");
        for leak in [SECRET, "token-of-alice", "p.html", "vlaue"] {
            assert!(!r.body.contains(leak), "{source} shows {leak}: {}", r.body);
        }
        for leak in [SECRET, "token-of-alice"] {
            assert!(!log.contains(leak), "{source} logs {leak}: {log}");
        }
    }
}

#[tokio::test]
async fn an_unknown_static_file_is_named_as_the_reason_without_quoting_it() {
    async fn page(visitor: Visitor) -> impl IntoResponse {
        visitor.page("p.html").with("value", SECRET)
    }
    let templates = Templates::from_sources([("p.html", "\n{{ static(value) }}")]).unwrap();
    let templates = templates.with_static(&StaticFiles::from_files([]).unwrap());
    let app = Router::new().route("/", get(page)).with_state(web(templates));
    let (r, log) = logs_of(send(&app, request("GET", "/", &[], ""))).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(log.contains("line=2") && log.contains("no such static file"), "{log}");
    assert!(!r.body.contains(SECRET) && !log.contains(SECRET), "{log}");
}

#[tokio::test]
async fn a_value_that_cannot_be_serialized_fails_the_page_without_quoting_it() {
    struct Broken;
    impl serde::Serialize for Broken {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom(SECRET))
        }
    }
    async fn page(visitor: Visitor) -> impl IntoResponse {
        visitor.page("p.html").with("broken", Broken)
    }
    for source in ["{{ broken }}", "{{ broken.x }}", "{% if broken %}x{% endif %}{{ broken }}"] {
        let templates = Templates::from_sources([("p.html", source)]).unwrap();
        let app = Router::new().route("/", get(page)).with_state(web(templates));
        let (r, log) = logs_of(send(&app, request("GET", "/", &[], ""))).await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{source}: {}", r.body);
        assert!(!r.body.contains(SECRET) && !log.contains(SECRET), "{source}: {log}");
    }
}

#[tokio::test]
async fn tokens_and_submitted_values_are_not_logged() {
    let (router, _) = app();
    let router = apply_base_layers(router);
    let body = format!("csrf_token=token-of-alice&name=&password={SECRET}");
    let (r, log) = logs_of(post(&router, "/", &[ALICE], body)).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!log.is_empty(), "the base layers trace requests");
    assert!(!log.contains("token-of-alice") && !log.contains(SECRET), "{log}");
}
