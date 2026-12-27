//! Templates, pages and forms through a small router with a stand-in authenticator. The real one (sessions, bearer
//! tokens) is exercised by `examples/blog/tests/pages.rs`.

mod common;

use axum::Router;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use caravel_web::{TemplateError, Templates, Visitor};
use common::{ALICE, SECRET, URLENCODED, app, post, render, request, send, web};

// ----- templates and pages ------------------------------------------------

#[tokio::test]
async fn values_are_escaped_in_text_and_attributes() {
    let r = render("<p title=\"{{ hostile }}\">{{ hostile }}</p>", &[]).await;
    assert_eq!(r.status, StatusCode::OK);
    let escaped = "&lt;b x=&#x27;y&#x27; z=&quot;&amp;&quot;&gt;";
    assert_eq!(r.body, format!("<p title=\"{escaped}\">{escaped}</p>"));
    assert_eq!(r.headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(r.headers[header::CACHE_CONTROL], "no-store");
    assert!(r.headers["content-security-policy"].to_str().unwrap().contains("default-src 'self'"));
}

#[tokio::test]
async fn a_missing_template_and_a_replaced_context_key_are_500() {
    async fn missing(visitor: Visitor) -> impl IntoResponse {
        visitor.page("nope.html")
    }
    async fn replaced(visitor: Visitor) -> impl IntoResponse {
        visitor.page("p.html").with("csrf_input", SECRET)
    }
    let templates = Templates::from_sources([("p.html", "{{ csrf_input }}")]).unwrap();
    let app = Router::new().route("/m", get(missing)).route("/r", get(replaced)).with_state(web(templates));
    for uri in ["/m", "/r"] {
        let r = send(&app, request("GET", uri, &[], "")).await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{uri}");
        assert!(!r.body.contains("nope") && !r.body.contains(SECRET), "{}", r.body);
    }
}

#[tokio::test]
async fn each_caller_gets_their_own_token_and_anonymous_callers_none() {
    let source = "{% if caller %}{{ caller.username }}{% else %}nobody{% endif %}|{{ csrf_input }}";
    let field = |t: &str| format!("<input type=\"hidden\" name=\"csrf_token\" value=\"{t}\">");
    assert_eq!(render(source, &[]).await.body, "nobody|");
    for user in ["alice", "bob"] {
        let r = render(source, &[("cookie", &format!("user={user}"))]).await;
        assert_eq!(r.body, format!("{user}|{}", field(&format!("token-of-{user}"))));
        assert_eq!(r.headers[header::CACHE_CONTROL], "no-store");
    }
    // A token is an attribute value like any other.
    let r = render(source, &[("cookie", "user=\"><script>")]).await;
    assert!(!r.body.contains("<script>"), "{}", r.body);
}

#[tokio::test]
async fn an_expired_session_is_signed_out_but_a_bad_bearer_token_is_401() {
    let source = "{% if caller %}in{% else %}out{% endif %}";
    let r = render(source, &[("cookie", "user=expired")]).await;
    assert_eq!((r.status, r.body.as_str()), (StatusCode::OK, "out"));
    let r = render(source, &[("authorization", "Bearer nope")]).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(r.body.starts_with("<!doctype html>"));
}

#[test]
fn unusable_templates_are_startup_errors() {
    let load = |name, source| Templates::from_sources([(name, source)]).err().unwrap();
    assert!(matches!(load("a.txt", "x"), TemplateError::NotHtml(n) if n == "a.txt"));
    let e = load("a.html", "ok\n{% if %}");
    assert!(matches!(e, TemplateError::Syntax(_)));
    assert!(e.to_string().contains("a.html:2"), "{e}");
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn reloading_reads_known_templates_only() {
    async fn page(visitor: Visitor) -> impl IntoResponse {
        visitor.page("p.html")
    }
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("templates");
    std::fs::create_dir(&folder).unwrap();
    let write = |text: &str| std::fs::write(folder.join("p.html"), text).unwrap();
    std::fs::write(dir.path().join("outside.html"), "OUTSIDE").unwrap();
    std::fs::write(folder.join("new.html"), "NEW").unwrap();

    let embedded = Templates::from_sources([("p.html", "embedded")]).unwrap();
    assert!(matches!(embedded.clone().reload_from(&folder), Err(TemplateError::Read { .. })));
    write("first");
    let app = Router::new().route("/", get(page)).with_state(web(embedded.reload_from(&folder).unwrap()));
    let get = || send(&app, request("GET", "/", &[], ""));
    assert_eq!(get().await.body, "first");
    write("second");
    assert_eq!(get().await.body, "second");
    let abs = folder.join("p.html").to_str().unwrap().to_owned();
    for hostile in [
        "{% include '../outside.html' %}",
        "{% include 'new.html' %}",
        &format!("{{% include '{abs}' %}}"),
        "{% if %}",
    ] {
        write(hostile);
        let r = get().await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{hostile}");
        assert!(!r.body.contains("OUTSIDE") && !r.body.contains("NEW"));
    }
    std::fs::remove_file(folder.join("p.html")).unwrap();
    assert_eq!(get().await.status, StatusCode::INTERNAL_SERVER_ERROR);
}

/// Runs only with `cargo test --release`.
#[cfg(not(debug_assertions))]
#[test]
fn a_release_build_cannot_read_templates_from_disk() {
    let templates = Templates::from_sources([("p.html", "x")]).unwrap();
    assert!(matches!(templates.reload_from("."), Err(TemplateError::ReloadUnavailable)));
}

// ----- forms --------------------------------------------------------------

#[tokio::test]
async fn a_valid_form_reaches_the_handler_decoded_and_redirects() {
    let (router, app) = app();
    let r = post(&router, "/", &[], "name=Ren%C3%A9+%26+co%2B&password=long+enough&newsletter=on").await;
    assert_eq!(
        (r.status, &r.headers[header::LOCATION]),
        (StatusCode::SEE_OTHER, &"/welcome".parse().unwrap())
    );
    let r = post(&router, "/", &[ALICE], "csrf_token=token-of-alice&name=A&password=long+enough").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    // A script may keep using the header.
    let r =
        post(&router, "/", &[ALICE, ("x-csrf-token", "token-of-alice")], "name=B&password=long+enough").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let expected = [("anonymous", "René & co+"), ("alice", "A"), ("alice", "B")];
    assert_eq!(*app.saved.lock().unwrap(), expected.map(|(c, n)| (c.to_owned(), n.to_owned())));
}

#[tokio::test]
async fn csrf_token_missing_wrong_foreign_or_in_the_query_is_403() {
    let (router, app) = app();
    let fields = "&name=A&password=long+enough";
    let right = ("x-csrf-token", "token-of-alice");
    for (uri, headers, token, status) in [
        ("/", vec![ALICE], "", 403),
        ("/", vec![ALICE], "csrf_token=", 403),
        ("/", vec![ALICE], "csrf_token=wrong", 403),
        ("/", vec![ALICE], "csrf_token=token-of-bob", 403),
        ("/", vec![ALICE], "csrf_token=token-of-alice%0D%0A", 403),
        ("/", vec![ALICE], "csrf_token=token-of-alice%00", 403),
        ("/", vec![ALICE], "CSRF_TOKEN=token-of-alice", 403),
        ("/?csrf_token=token-of-alice", vec![ALICE], "", 403),
        ("/?csrf_token=token-of-alice", vec![ALICE], "csrf_token=wrong", 403),
        // The field replaces the header; a wrong or unusable one is not rescued by it.
        ("/", vec![ALICE, right], "csrf_token=wrong", 403),
        ("/", vec![ALICE, right], "csrf_token=%0A", 403),
        ("/", vec![ALICE], "csrf_token=token-of-alice&csrf_token=token-of-alice", 400),
        ("/", vec![ALICE], "csrf_token=wrong&csrf_token=token-of-alice", 400),
        ("/", vec![("authorization", "Bearer nope")], "", 401),
    ] {
        let r = post(&router, uri, &headers, format!("{token}{fields}")).await;
        assert_eq!(r.status.as_u16(), status, "{uri} {token}");
        assert!(!r.body.contains("token-of"), "{}", r.body);
    }
    // The token is judged before the data: a refused caller learns nothing about the fields.
    let r = post(&router, "/", &[ALICE], "name=&extra=1").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(app.saved.lock().unwrap().is_empty());
}

#[tokio::test]
async fn anonymous_forms_from_other_sites_are_403() {
    let (router, app) = app();
    let own = ("origin", "http://localhost:8000");
    let trusted = ("origin", "https://www.example.com");
    let cases: &[(&[(&str, &str)], u16)] = &[
        (&[own], 303),
        (&[own, ("sec-fetch-site", "same-origin")], 303),
        (&[trusted, ("sec-fetch-site", "cross-site")], 303),
        (&[("origin", "http://evil.test")], 403),
        (&[("origin", "null")], 403),
        (&[("sec-fetch-site", "cross-site")], 403),
        (&[own, ("sec-fetch-site", "cross-site")], 403),
        // A dead session is an anonymous caller, not a way around the check.
        (&[("cookie", "user=expired"), own], 303),
        (&[("cookie", "user=expired"), ("origin", "http://evil.test")], 403),
    ];
    for (headers, status) in cases {
        let r = post(&router, "/", headers, "name=A&password=long+enough").await;
        assert_eq!(r.status.as_u16(), *status, "{headers:?}");
    }
    assert_eq!(app.saved.lock().unwrap().len(), 4);
    // The same holds for a handler that extracts only the visitor.
    for (headers, status) in [(&[own][..], 200), (&[("origin", "http://evil.test")], 403)] {
        assert_eq!(post(&router, "/visitor", headers, "").await.status.as_u16(), status);
    }
}

#[tokio::test]
async fn other_methods_types_and_malformed_or_oversized_bodies_are_refused() {
    let (router, app) = app();
    for method in ["GET", "PUT", "DELETE"] {
        let r = send(&router, request(method, "/", &[URLENCODED], "name=A&password=long+enough")).await;
        assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
    }
    for (content_type, status) in [
        ("application/x-www-form-urlencoded; charset=UTF-8", 303),
        ("Application/X-WWW-Form-URLencoded", 303),
        ("application/x-www-form-urlencoded; charset=utf-16", 415),
        ("application/x-www-form-urlencoded-not", 415),
        ("multipart/form-data; boundary=x", 415),
        ("text/plain", 415),
        ("application/json", 415),
        ("", 415),
    ] {
        let r = post(&router, "/", &[("content-type", content_type)], "name=A&password=long+enough").await;
        assert_eq!(r.status.as_u16(), status, "{content_type}");
    }
    let r = send(&router, request("POST", "/", &[], "name=A&password=long+enough")).await;
    assert_eq!(r.status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "no content type");
    let saved = app.saved.lock().unwrap().len();

    let long_name = format!("{}=1", "n".repeat(101));
    let many = |n: usize| (0..n).map(|i| format!("f{i}=1")).collect::<Vec<_>>().join("&");
    for (body, status) in [
        ("name=%FF%FE".to_owned(), 400),
        ("n%FFme=x".to_owned(), 400),
        ("name=%C3".to_owned(), 400),
        ("na%00me=x".to_owned(), 400),
        (long_name, 400),
        (many(101), 400),
        (many(100), 422),
        ("&".repeat(1000), 422),
        (format!("name={}", "x".repeat(1024 * 1024)), 413),
    ] {
        let r = post(&router, "/", &[], body.clone()).await;
        assert_eq!(r.status.as_u16(), status, "{}", &body[..body.len().min(40)]);
        assert!(r.headers[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
    }
    // Raw bytes.
    let r = post(&router, "/", &[], b"name=\xff".to_vec()).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(app.saved.lock().unwrap().len(), saved);
}

#[tokio::test]
async fn mistakes_come_back_with_messages_and_escaped_values_but_never_a_secret() {
    let (router, app) = app();
    let hostile = "%22%3E%3Cscript%3Ealert(1)%3C%2Fscript%3E";
    let cases = [
        // (body, name errors, password errors, other errors)
        ("", "This field is required.", "This field is required.,Too short.", ""),
        ("name=+&password=short", "This field may not be blank.", "Too short.", ""),
        ("name=A&name=B&password=long+enough", "This field was sent more than once.", "", ""),
        ("name=A%00&password=long+enough", "Null characters are not allowed.", "", ""),
        ("name=A&password=long+enough&is_admin=1", "", "", "is_admin: Unknown field."),
        ("name=A&password=long+enough&newsletter=x", "", "", "Odd newsletter."),
    ];
    for (body, name, password, other) in cases {
        let r = post(&router, "/", &[], body).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(r.body.ends_with(&format!("[{name}][{password}][{other}]")), "{body}: {}", r.body);
        assert!(!r.body.contains('\0'));
    }
    let r = post(&router, "/", &[], format!("name={hostile}&password=short&{hostile}=1")).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!r.body.contains("<script>"), "{}", r.body);
    assert_eq!(r.body.matches("&quot;&gt;&lt;script&gt;alert(1)").count(), 2, "value and error: {}", r.body);

    let r = post(&router, "/", &[], format!("password={SECRET}&password={SECRET}")).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!r.body.contains(SECRET), "{}", r.body);
    assert!(app.saved.lock().unwrap().is_empty());

    // Shown again to a signed-in caller, the form has their token so that it can be sent again.
    let r = post(&router, "/", &[ALICE], "csrf_token=token-of-alice&name=").await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.body.contains("value=\"token-of-alice\""));
    let r = send(&router, request("GET", "/blank", &[], "")).await;
    assert!(r.body.ends_with("[][][]"), "{}", r.body);
}
