//! The public HTML front end (`caravel-web`, ADR-0024) through the real router, a real database and the admin's real
//! sessions. Runs on SQLite and PostgreSQL alike.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use blog::comment;
use blog::pages::COMMENTS_PER_WINDOW;
use caravel_admin::permissions::{self, Action};
use caravel_admin::{AdminConfig, auth};
use caravel_http::{RateLimiter, random_token};
use caravel_web::{Templates, Web};
use common::{Resp, Session, TestApp};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait, IntoActiveModel, PaginatorTrait, QueryOrder};
use serde_json::json;

const HOSTILE: &str = "\"'><script>alert(1)</script><img src=x onerror=alert(2)>&amp;";

async fn comments(app: &TestApp) -> Vec<comment::Model> {
    comment::Entity::find().order_by_asc(comment::Column::Id).all(&app.db).await.unwrap()
}

/// Percent-encode everything, so that any text survives as a form value.
fn enc(s: &str) -> String {
    s.bytes().map(|b| format!("%{b:02X}")).collect()
}

fn assert_page(r: &Resp, status: StatusCode) {
    assert_eq!(r.status, status, "{:?}", r.body);
    assert_eq!(r.headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(r.headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        r.headers["content-security-policy"],
        "default-src 'self'; img-src 'self' data:; object-src 'none'; \
         base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    );
    assert_eq!(r.headers["x-content-type-options"], "nosniff");
    assert_eq!(r.headers["x-frame-options"], "DENY");
    let html = r.html();
    // The CSP would block these; the pages must not rely on them in the first place.
    for inline in ["<script", "<style", " style=", " onclick="] {
        assert!(!html.contains(inline), "{inline} in {html}");
    }
}

#[tokio::test]
async fn the_index_lists_published_posts_only() {
    let app = TestApp::new().await;
    let r = app.get("/", None).await;
    assert_page(&r, StatusCode::OK);
    assert!(r.html().contains("Nothing published yet."));

    let first = app.add_post("First", "one", true).await;
    app.add_post("Hidden draft", "two", false).await;
    let third = app.add_post("Third", "three", true).await;
    let admin = app.login().await;
    for session in [None, Some(&admin)] {
        let r = app.get("/", session).await;
        assert_page(&r, StatusCode::OK);
        let html = r.html();
        assert!(!html.contains("Hidden draft"));
        let at = |id: i32| html.find(&format!("href=\"/posts/{id}\"")).unwrap();
        assert!(at(third) < at(first), "newest first");
    }
    // The JSON endpoint and the admin are where they were.
    assert_eq!(app.get("/api/posts", None).await.body.as_array().unwrap().len(), 2);
    assert!(app.get("/admin/", None).await.html().contains("<div id=\"root\">"));
}

#[tokio::test]
async fn an_unpublished_post_cannot_be_told_from_a_missing_one() {
    let app = TestApp::new().await;
    let draft = app.add_post("Hidden draft", "secret content", false).await;
    let published = app.add_post("Public", "x", true).await;
    let admin = app.login().await;
    assert_page(&app.get(&format!("/posts/{published}"), None).await, StatusCode::OK);

    for session in [None, Some(&admin)] {
        let missing = app.get("/posts/999999", session).await;
        assert_page(&missing, StatusCode::NOT_FOUND);
        for id in [&draft.to_string(), "0", "-1", "abc", "99999999999999999999999", "2147483648", "1%27"] {
            let r = app.get(&format!("/posts/{id}"), session).await;
            assert_page(&r, StatusCode::NOT_FOUND);
            assert_eq!(r.html(), missing.html(), "{id}");
            assert_eq!(r.headers, missing.headers, "{id}");
        }
    }
    // Commenting reveals nothing either.
    let missing = app.post_form("/posts/999999/comments", "author=a&body=x", None, &[]).await;
    let hidden = app.post_form(&format!("/posts/{draft}/comments"), "author=a&body=x", None, &[]).await;
    assert_page(&hidden, StatusCode::NOT_FOUND);
    assert_eq!((hidden.html(), &hidden.headers), (missing.html(), &missing.headers));
    let invalid = app.post_form(&format!("/posts/{draft}/comments"), "", None, &[]).await;
    assert_eq!(invalid.html(), missing.html());
    assert!(comments(&app).await.is_empty());
}

#[tokio::test]
async fn anonymous_and_signed_in_visitors_comment() {
    let app = TestApp::new().await;
    let id = app.add_post("Hello", "World", true).await;
    let (page, url) = (format!("/posts/{id}"), format!("/posts/{id}/comments"));

    let r = app.get(&page, None).await;
    assert_page(&r, StatusCode::OK);
    assert!(r.html().contains("No comments yet.") && !r.html().contains("csrf_token"));
    assert!(r.html().contains("<label for=\"author\">") && r.html().contains("<label for=\"body\">"));
    assert!(!r.html().contains("aria-invalid"));

    // Post, redirect, get. CRLF, as browsers send it, is stored as LF.
    let r = app.post_form(&url, "author=+Ren%C3%A9+&body=one%0D%0Atwo", None, &[]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{:?}", r.body);
    assert_eq!(r.headers[header::LOCATION], format!("{page}#comments"));

    // A signed-in visitor, staff or not, comments under the username; the form has no name field.
    let reader = app.nonstaff_session("reader").await;
    let r = app.get(&page, Some(&reader)).await;
    assert!(r.html().contains("You comment as reader.") && !r.html().contains("name=\"author\""));
    assert!(r.html().contains(&format!("name=\"csrf_token\" value=\"{}\"", reader.csrf)));
    let r = app
        .post_form(&url, format!("csrf_token={}&body=three", reader.csrf), Some(&reader.cookie), &[])
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{:?}", r.body);

    let rows: Vec<_> =
        comments(&app).await.into_iter().map(|c| (c.post_id, c.author, c.signed_in, c.body)).collect();
    let expected = [("René", false, "one\ntwo"), ("reader", true, "three")];
    assert_eq!(rows, expected.map(|(a, s, b)| (id, a.to_owned(), s, b.to_owned())));
    let r = app.get(&page, None).await;
    assert!(r.html().find("three").unwrap() < r.html().find("one\ntwo").unwrap(), "newest first");
    assert_eq!(r.html().matches("(signed in)").count(), 1);
}

#[tokio::test]
async fn hostile_text_is_shown_as_text_everywhere() {
    let app = TestApp::new().await;
    let id = app.add_post(HOSTILE, HOSTILE, true).await;
    let url = format!("/posts/{id}/comments");
    let r = app.post_form(&url, format!("author={0}&body={0}", enc(HOSTILE)), None, &[]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);

    let escaped = "&quot;&#x27;&gt;&lt;script&gt;alert(1)&lt;&#x2f;script&gt;&lt;img src=x onerror=alert(2)&gt;&amp;amp;";
    let index = app.get("/", None).await;
    assert_page(&index, StatusCode::OK);
    assert_eq!(index.html().matches(escaped).count(), 1);
    let page = app.get(&format!("/posts/{id}"), None).await;
    assert_page(&page, StatusCode::OK);
    // <title>, <h1>, content, comment author, comment body.
    assert_eq!(page.html().matches(escaped).count(), 5, "{}", page.html());

    // The rejected form: in an attribute (author), in a textarea (body), and in the message (field name).
    let long = format!("</textarea>{HOSTILE}{}", "x".repeat(2001));
    let body = format!("author={0}&body={1}&{0}=1", enc(HOSTILE), enc(&long));
    let r = app.post_form(&url, body, None, &[]).await;
    assert_page(&r, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.html().contains(&format!("value=\"{escaped}\"")), "{}", r.html());
    assert!(r.html().contains(&format!("&lt;&#x2f;textarea&gt;{escaped}")));
    assert!(r.html().contains(&format!("{escaped}: Unknown field.")));
    assert!(!r.html().contains("<img"));
    assert_eq!(r.html().matches("</textarea>").count(), 1);
}

#[tokio::test]
async fn a_rejected_form_keeps_the_input_and_links_messages_to_fields() {
    let app = TestApp::new().await;
    let id = app.add_post("Hello", "World", true).await;
    let url = format!("/posts/{id}/comments");
    let send = async |body: String| app.post_form(&url, body, None, &[("x-test-ip", &next_ip())]).await;

    let r = send("author=+&body=kept+text".into()).await;
    assert_page(&r, StatusCode::UNPROCESSABLE_ENTITY);
    let html = r.html();
    assert!(html.contains("role=\"alert\""), "{html}");
    assert!(html.contains("aria-invalid=\"true\" aria-describedby=\"author-error\""), "{html}");
    assert!(html.contains("id=\"author-error\">This field may not be blank.<"), "{html}");
    assert!(!html.contains("body-error"), "{html}");
    assert!(html.contains("kept text</textarea>"), "{html}");

    for (body, message) in [
        ("body=x".to_owned(), "id=\"author-error\">This field is required."),
        ("author=a".to_owned(), "id=\"body-error\">This field is required."),
        ("author=a&body=+%0D%0A".to_owned(), "id=\"body-error\">This field may not be blank."),
        (format!("author={}&body=x", "é".repeat(151)), "no more than 150 characters"),
        (format!("author=a&body={}", "é".repeat(2001)), "no more than 2000 characters"),
        ("author=a%00&body=x".to_owned(), "Null characters are not allowed."),
        ("author=a&body=x&body=y".to_owned(), "This field was sent more than once."),
        ("author=a&body=x&id=7".to_owned(), "id: Unknown field."),
    ] {
        let r = send(body.clone()).await;
        assert_page(&r, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(r.html().contains(message), "{message}: {}", r.html());
    }
    assert!(comments(&app).await.is_empty());
    // The limits themselves are fine, on both databases.
    let r = send(format!("author={}&body={}", "é".repeat(150), "é".repeat(2000))).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
}

/// A fresh client address, for tests that send more forms than one address may.
fn next_ip() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("10.77.{}.{}:1", n / 250, n % 250)
}

#[tokio::test]
async fn the_csrf_token_of_the_own_session_is_required() {
    let app = TestApp::new().await;
    let id = app.add_post("Hello", "World", true).await;
    let url = format!("/posts/{id}/comments");
    let (alice, bob) = (app.nonstaff_session("alice").await, app.restricted_session("bob").await);
    let send = async |uri: &str, s: &Session, body: String, extra: &[(&str, &str)]| {
        let ip = next_ip();
        let mut all = vec![("x-test-ip", ip.as_str())];
        all.extend_from_slice(extra);
        app.post_form(uri, body, Some(&s.cookie), &all).await
    };
    let own = format!("csrf_token={}&body=x", alice.csrf);

    for (uri, body, extra) in [
        (url.clone(), "body=x".to_owned(), vec![]),
        (url.clone(), "csrf_token=&body=x".to_owned(), vec![]),
        (url.clone(), format!("csrf_token={}&body=x", bob.csrf), vec![]),
        (url.clone(), format!("csrf_token={}x&body=x", alice.csrf), vec![]),
        (format!("{url}?csrf_token={}", alice.csrf), "body=x".to_owned(), vec![]),
        // The right token does not excuse the wrong origin.
        (url.clone(), own.clone(), vec![("origin", "http://evil.test")]),
        (url.clone(), own.clone(), vec![("origin", "null")]),
    ] {
        let r = send(&uri, &alice, body.clone(), &extra).await;
        assert_page(&r, StatusCode::FORBIDDEN);
        assert!(!r.html().contains(&alice.csrf) && !r.html().contains(&bob.csrf));
    }
    assert!(comments(&app).await.is_empty());
    assert_eq!(send(&url, &alice, own.clone(), &[]).await.status, StatusCode::SEE_OTHER);

    // Each session's page carries its own token and nobody else's.
    let page = format!("/posts/{id}");
    let html = [None, Some(&alice), Some(&bob)].map(|s| app.get(&page, s));
    let [anonymous, a, b] = html;
    let (anonymous, a, b) = (anonymous.await, a.await, b.await);
    assert!(!anonymous.html().contains("csrf_token"));
    assert!(a.html().contains(&alice.csrf) && !a.html().contains(&bob.csrf));
    assert!(b.html().contains(&bob.csrf) && !b.html().contains(&alice.csrf));

    // After logout the old form is an anonymous one: no name, so it is shown again, now asking for it.
    let r = app.send(Method::POST, "/admin/api/logout", None, Some(&bob), &[]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = send(&url, &bob, format!("csrf_token={}&body=late", bob.csrf), &[]).await;
    assert_page(&r, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.html().contains("name=\"author\"") && r.html().contains("late</textarea>"));
    assert!(!r.html().contains(&bob.csrf));
}

#[tokio::test]
async fn an_expired_session_does_not_lock_out_of_public_pages() {
    let app = TestApp::new().await;
    let id = app.add_post("Hello", "World", true).await;
    let s = app.login().await;
    let row = auth::session::Entity::find().one(&app.db).await.unwrap().unwrap();
    let mut row = row.into_active_model();
    row.expires_at = Set(1);
    row.update(&app.db).await.unwrap();
    let r = app.get(&format!("/posts/{id}"), Some(&s)).await;
    assert_page(&r, StatusCode::OK);
    assert!(!r.html().contains(&s.csrf) && !r.html().contains("Signed in as"));
}

#[tokio::test]
async fn anonymous_forms_are_accepted_from_this_or_a_trusted_site_only() {
    let mut config = AdminConfig::default();
    config.trusted_origins = vec!["https://www.example.com".into()];
    let app = TestApp::with_config(config).await;
    let id = app.add_post("Hello", "World", true).await;
    let url = format!("/posts/{id}/comments");
    let cases: &[(&[(&str, &str)], StatusCode)] = &[
        (&[], StatusCode::SEE_OTHER),
        (&[("sec-fetch-site", "same-origin")], StatusCode::SEE_OTHER),
        (&[("origin", "https://www.example.com"), ("sec-fetch-site", "cross-site")], StatusCode::SEE_OTHER),
        (&[("origin", "http://evil.test")], StatusCode::FORBIDDEN),
        (&[("origin", "http://localhost:8000.evil.test")], StatusCode::FORBIDDEN),
        (&[("origin", "null")], StatusCode::FORBIDDEN),
        (&[("sec-fetch-site", "cross-site")], StatusCode::FORBIDDEN),
        // A stale cookie does not turn the check off.
        (&[("origin", "http://evil.test"), ("cookie", "caravel_admin_session=dead")], StatusCode::FORBIDDEN),
    ];
    for (headers, status) in cases {
        let ip = next_ip();
        let mut all = headers.to_vec();
        all.push(("x-test-ip", &ip));
        let r = app.post_form(&url, "author=a&body=x", None, &all).await;
        assert_eq!(r.status, *status, "{headers:?}");
    }
    assert_eq!(comments(&app).await.len(), 3);
}

#[tokio::test]
async fn bearer_callers_need_no_csrf_token_and_are_never_shown_one() {
    let app = TestApp::new().await;
    let id = app.add_post("Hello", "World", true).await;
    let url = format!("/posts/{id}/comments");
    let admin = app.login().await;
    let issued = app
        .post(
            "/admin/api/tokens",
            json!({"username": "admin", "name": "ci", "ttl_seconds": 3600}),
            Some(&admin),
        )
        .await;
    let bearer = format!("Bearer {}", issued.body["token"].as_str().unwrap());
    let auth = [("authorization", bearer.as_str())];

    let r = app.send(Method::GET, &format!("/posts/{id}"), None, None, &auth).await;
    assert_page(&r, StatusCode::OK);
    assert!(r.html().contains("Signed in as admin") && !r.html().contains("csrf_token"));
    let r = app.post_form(&url, "body=from+a+script", None, &auth).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{:?}", r.body);
    assert_eq!(comments(&app).await[0].author, "admin");

    // Both credentials at once, or an invalid one: refused as everywhere else, with a page instead of JSON.
    let body = format!("csrf_token={}&body=x", admin.csrf);
    assert_page(&app.post_form(&url, body, Some(&admin.cookie), &auth).await, StatusCode::BAD_REQUEST);
    let bad = [("authorization", "Bearer cv_00000000_nope")];
    assert_page(&app.post_form(&url, "author=a&body=x", None, &bad).await, StatusCode::UNAUTHORIZED);
    assert_eq!(comments(&app).await.len(), 1);
}

#[tokio::test]
async fn malformed_requests_get_an_error_page_with_all_headers() {
    let app = TestApp::new().await;
    let id = app.add_post("Hello", "World", true).await;
    let url = format!("/posts/{id}/comments");
    let many: String = (0..101).map(|i| format!("f{i}=&")).collect();
    let big = format!("author=a&body={}", "x".repeat(1024 * 1024));
    for (body, content_type, status) in [
        ("author=a&body=%FF".as_bytes(), None, 400),
        (b"author=a&body=\xff\xfe", None, 400),
        (many.as_bytes(), None, 400),
        (b"{}", Some("application/json"), 415),
        (b"--x--", Some("multipart/form-data; boundary=x"), 415),
        (big.as_bytes(), None, 413),
    ] {
        let extra: Vec<_> = content_type.map(|c| ("content-type", c)).into_iter().collect();
        let r = app.post_form(&url, body.to_vec(), None, &extra).await;
        assert_page(&r, StatusCode::from_u16(status).unwrap());
    }
    // Refused by its Content-Length before any handler runs: not one of our pages, but with the headers.
    let r = app.post_form(&url, big.clone(), None, &[("content-length", &big.len().to_string())]).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
    for h in ["content-security-policy", "x-content-type-options", "x-frame-options", "cache-control"] {
        assert!(r.headers.contains_key(h), "{h}");
    }
    for method in [Method::GET, Method::PUT, Method::DELETE] {
        assert_eq!(app.send(method, &url, None, None, &[]).await.status, StatusCode::METHOD_NOT_ALLOWED);
    }
    assert!(comments(&app).await.is_empty());
}

#[tokio::test]
async fn head_answers_like_get_without_a_body() {
    let app = TestApp::new().await;
    let id = app.add_post("Hello", "World", true).await;
    let css = stylesheet_url(app.get("/", None).await.html());
    for uri in ["/", &format!("/posts/{id}"), "/posts/999999", &css] {
        let get = app.get(uri, None).await;
        let head = app.send(Method::HEAD, uri, None, None, &[]).await;
        assert_eq!(head.status, get.status, "{uri}");
        assert_eq!(head.html(), "", "{uri}");
        for h in ["content-type", "cache-control", "content-security-policy"] {
            assert_eq!(head.headers[h], get.headers[h], "{uri} {h}");
        }
    }
}

/// The address of the stylesheet in a page of the blog.
fn stylesheet_url(html: &str) -> String {
    let (_, rest) = html.split_once("<link rel=\"stylesheet\" href=\"").unwrap();
    rest.split_once('"').unwrap().0.to_owned()
}

#[tokio::test]
async fn static_files_are_cached_by_content_and_leave_the_policy_alone() {
    let app = TestApp::new().await;
    let page = app.get("/", None).await;
    let css = stylesheet_url(page.html());
    assert!(
        css.starts_with("/static/blog.") && css.ends_with(".css") && css.len() > "/static/blog.css".len()
    );
    let r = app.get(&css, None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers[header::CONTENT_TYPE], "text/css; charset=utf-8");
    assert_eq!(r.headers[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
    for h in ["content-security-policy", "x-content-type-options", "x-frame-options"] {
        assert_eq!(r.headers[h], page.headers[h], "{h}");
    }
    let etag = r.headers[header::ETAG].to_str().unwrap();
    let again = app.send(Method::GET, &css, None, None, &[("if-none-match", etag)]).await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
    let plain = app.get("/static/blog.css", None).await;
    assert_eq!(
        (plain.status, &plain.headers[header::CACHE_CONTROL]),
        (StatusCode::OK, &"no-cache".parse().unwrap())
    );
    let icon = app.get("/static/icon.svg", None).await;
    assert_eq!(icon.headers[header::CONTENT_DISPOSITION], "attachment");
    assert_eq!(app.get("/static/", None).await.status, StatusCode::NOT_FOUND);
    for uri in ["/static/blog.0123456789ab.css", "/static/..%2fsrc%2flib.rs"] {
        assert_page(&app.get(uri, None).await, StatusCode::NOT_FOUND);
    }
    assert_eq!(app.send(Method::POST, &css, None, None, &[]).await.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn comments_are_rate_limited_per_address() {
    let app = TestApp::new().await;
    let id = app.add_post("Hello", "World", true).await;
    let url = format!("/posts/{id}/comments");
    // Every attempt counts, invalid ones included.
    for i in 0..COMMENTS_PER_WINDOW {
        let body = if i % 2 == 0 { "author=a&body=x" } else { "" };
        let r = app.post_form(&url, body, None, &[("x-test-ip", &format!("10.8.0.1:{}", i + 1))]).await;
        assert_ne!(r.status, StatusCode::TOO_MANY_REQUESTS, "attempt {i}");
    }
    let r = app.post_form(&url, "author=a&body=x", None, &[("x-test-ip", "10.8.0.1:99")]).await;
    assert_page(&r, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers[header::RETRY_AFTER].to_str().unwrap().parse::<u64>().unwrap() >= 1);
    // Reading goes on, and so does everyone else.
    let read =
        app.send(Method::GET, &format!("/posts/{id}"), None, None, &[("x-test-ip", "10.8.0.1:99")]).await;
    assert_eq!(read.status, StatusCode::OK);
    let r = app.post_form(&url, "author=a&body=x", None, &[("x-test-ip", "10.8.0.2:1")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn the_comment_limit_is_shared_through_redis() {
    let Some(url) = std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty()) else {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_URL to run the Redis tests");
        return;
    };
    let mut config = AdminConfig::default();
    config.redis_url = Some(url);
    config.redis_prefix = format!("caravel-test:{}", &random_token()[..12]);
    let (a, b) = (TestApp::with_config(config.clone()).await, TestApp::with_config(config).await);
    for app in [&a, &b] {
        app.add_post("Hello", "World", true).await;
    }
    for _ in 0..COMMENTS_PER_WINDOW {
        let r = a.post_form("/posts/1/comments", "author=a&body=x", None, &[]).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER);
    }
    let r = b.post_form("/posts/1/comments", "author=a&body=x", None, &[]).await;
    assert_page(&r, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_template_that_fails_to_render_is_a_generic_500() {
    let mut app = TestApp::new().await;
    app.add_post("Hello", "World", true).await;
    let admin = app.login().await;
    let templates = Templates::from_sources([(
        "index.html",
        "{{ csrf_input }}{% for p in posts %}{{ p.tilte }}{% endfor %}",
    )])
    .unwrap();
    let site = <blog::Blog as caravel_cli::Project>::admin_site(app.db.clone(), AdminConfig::default());
    let web = Web::new(templates, Arc::new(site.authenticator()), vec![]);
    let limiter = Arc::new(RateLimiter::new(1, Duration::from_secs(1)));
    app.router = caravel_http::apply_base_layers(blog::pages::router(app.db.clone(), web, limiter));
    for session in [None, Some(&admin)] {
        let r = app.get("/", session).await;
        assert_page(&r, StatusCode::INTERNAL_SERVER_ERROR);
        for leak in ["tilte", "index.html", "Hello", "undefined", admin.csrf.as_str()] {
            assert!(!r.html().contains(leak), "{leak}: {}", r.html());
        }
    }
}

#[tokio::test]
async fn staff_moderate_comments_in_the_admin_and_rest_does_not_know_them() {
    let app = TestApp::new().await;
    let id = app.add_post("Hello", "World", true).await;
    for body in ["spam", "fine"] {
        app.post_form(&format!("/posts/{id}/comments"), format!("author=a&body={body}"), None, &[]).await;
    }
    let records = "/admin/api/models/comments/records";
    assert_eq!(app.get(records, None).await.status, StatusCode::UNAUTHORIZED);
    let staff = app.restricted_session("staff").await;
    assert_eq!(app.get(records, Some(&staff)).await.status, StatusCode::NOT_FOUND);
    permissions::grant(&app.db, "staff", "comments", &[Action::View, Action::Delete]).await.unwrap();
    let list = app.get(&format!("{records}?filter.post_id={id}"), Some(&staff)).await;
    assert_eq!(list.body["total"], 2, "{:?}", list.body);
    let spam = comments(&app).await.into_iter().find(|c| c.body == "spam").unwrap().id;
    let r = app.write_fresh(Method::DELETE, &format!("{records}/{spam}"), None, &staff).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    let page = app.get(&format!("/posts/{id}"), None).await;
    assert!(page.html().contains("fine") && !page.html().contains("spam"));

    let admin = app.login().await;
    let api = app.get("/openapi.json", Some(&admin)).await;
    assert_eq!(api.status, StatusCode::OK);
    assert!(!api.body.to_string().to_lowercase().contains("comment"));
    assert_eq!(app.get("/api/v1/comments", Some(&admin)).await.status, StatusCode::NOT_FOUND);

    // Deleting a post takes its comments along.
    let post = format!("/admin/api/models/posts/records/{id}");
    let r = app.write_fresh(Method::DELETE, &post, None, &admin).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    assert_eq!(comment::Entity::find().count(&app.db).await.unwrap(), 0);
}

/// sqlx caches statements per connection by SQL text; on PostgreSQL a text used with two integer widths fails.
#[tokio::test]
async fn pages_admin_and_rest_share_connections() {
    let app = TestApp::new().await;
    let id = app.add_post("Hello", "World", true).await;
    let admin = app.login().await;
    app.post_form(&format!("/posts/{id}/comments"), "author=a&body=x", None, &[]).await;
    for _ in 0..15 {
        for uri in [
            format!("/posts/{id}"),
            format!("/admin/api/models/posts/records/{id}"),
            format!("/api/v1/posts/{id}"),
            format!("/admin/api/models/comments/records?filter.post_id={id}"),
            "/".to_owned(),
            "/api/posts".to_owned(),
            "/api/v1/posts".to_owned(),
        ] {
            for session in [None, Some(&admin)] {
                if session.is_some() || !uri.starts_with("/admin") {
                    assert_eq!(app.get(&uri, session).await.status, StatusCode::OK, "{uri}");
                }
            }
        }
    }
}

/// `BLOG_RELOAD_TEMPLATES`: a debug build uses the templates and static files of the source tree (`scripts/smoke.sh` checks that a
/// release build refuses the setting).
#[cfg(debug_assertions)]
#[tokio::test]
async fn the_reload_setting_serves_the_files_on_disk() {
    let mut app = TestApp::new().await;
    app.add_post("Hello", "World", true).await;
    let settings = blog::settings::BlogSettings::loader().environment([("BLOG_RELOAD_TEMPLATES", "true")]);
    app.router = blog::router(app.db.clone(), AdminConfig::default(), &settings.load().unwrap(), None);
    let r = app.get("/", None).await;
    assert_page(&r, StatusCode::OK);
    assert!(r.html().contains("Hello"));
    let css = app.get(&stylesheet_url(r.html()), None).await;
    assert_eq!(css.html(), include_str!("../static/blog.css"));
}
