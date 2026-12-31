//! Sign-in, sign-out and password recovery on public pages (ADR-0029), through the real router. Runs on SQLite and
//! PostgreSQL alike.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use caravel_admin::auth::{self, AuthError, session, user};
use caravel_admin::{AdminConfig, audit, resets, totp};
use caravel_core::mail::MailMessage;
use common::{PASSWORD, PUBLIC_URL, Resp, Session, TestApp};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, IntoActiveModel, PaginatorTrait,
    QueryFilter,
};
use serde_json::json;

const SIGN_IN: &str = "/accounts/sign-in";
const SIGN_OUT: &str = "/accounts/sign-out";
const CODE: &str = "/accounts/code";
const FORGOT: &str = "/accounts/forgot-password";
const RESET: &str = "/accounts/reset-password";
const NEW_PASSWORD: &str = "a different long password";

/// Percent-encode everything, so that any text survives as a form value.
fn enc(s: &str) -> String {
    s.bytes().map(|b| format!("%{b:02X}")).collect()
}

fn form(fields: &[(&str, &str)]) -> String {
    fields.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect::<Vec<_>>().join("&")
}

async fn sign_in(app: &TestApp, username: &str, password: &str, next: &str) -> Resp {
    app.post_form(SIGN_IN, form(&[("username", username), ("password", password), ("next", next)]), None, &[])
        .await
}

/// The new session's cookie, and what the page offers as its CSRF token.
async fn session_of(app: &TestApp, r: &Resp) -> Session {
    let cookie = r.headers[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();
    let page = app.get("/", Some(&Session { cookie: cookie.clone(), csrf: String::new() })).await;
    Session { csrf: hidden(&page, "csrf_token"), cookie }
}

fn hidden(page: &Resp, name: &str) -> String {
    let start = format!("name=\"{name}\" value=\"");
    let html = page.html();
    let at = html.find(&start).unwrap_or_else(|| panic!("no {name} in {html}")) + start.len();
    html[at..].split('"').next().unwrap().replace("&#x2f;", "/")
}

fn location(r: &Resp) -> &str {
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{:?}", r.body);
    r.headers[header::LOCATION].to_str().unwrap()
}

async fn events(app: &TestApp, event: &str) -> Vec<audit::entity::Model> {
    audit::entity::Entity::find().filter(audit::entity::Column::Event.eq(event)).all(&app.db).await.unwrap()
}

/// A non-staff account with an address.
async fn reader(app: &TestApp, email: &str) -> i32 {
    auth::create_user(&app.db, "reader", PASSWORD, false, false).await.unwrap();
    let id = app.user_id("reader").await;
    auth::set_email(&app.db, id, Some(email)).await.unwrap();
    id
}

async fn forgot(app: &TestApp, email: &str, extra: &[(&str, &str)]) -> Resp {
    app.post_form(FORGOT, form(&[("email", email)]), None, extra).await
}

/// The mail is sent after the answer.
async fn mails(app: &TestApp, count: usize) -> Vec<MailMessage> {
    for _ in 0..200 {
        if app.mailer.messages().len() >= count {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let sent = app.mailer.messages();
    assert_eq!(sent.len(), count, "{sent:?}");
    sent
}

/// Enough for a mail that must not come.
async fn no_mail(app: &TestApp, before: usize) {
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(app.mailer.messages().len(), before);
}

fn token_in(mail: &MailMessage) -> String {
    let text = mail.text().unwrap();
    let link = text.lines().find(|l| l.contains(RESET)).unwrap_or_else(|| panic!("no link in {text}"));
    link.strip_prefix(&format!("{PUBLIC_URL}{RESET}?token=")).unwrap_or_else(|| panic!("{link}")).to_owned()
}

async fn reset(app: &TestApp, token: &str, password: &str, again: &str) -> Resp {
    let body = form(&[("token", token), ("password", password), ("password_again", again)]);
    app.post_form(RESET, body, None, &[]).await
}

// ----- signing in and out -----------------------------------------------------

#[tokio::test]
async fn an_account_without_staff_signs_in_and_out_on_the_public_pages() {
    let app = TestApp::new().await;
    reader(&app, "reader@example.com").await;
    let page = app.get(SIGN_IN, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[header::CACHE_CONTROL], "no-store");
    assert!(
        page.html().contains("href=\"/accounts/forgot-password\"") && !page.html().contains("role=\"alert\"")
    );

    let r = sign_in(&app, "reader", PASSWORD, "").await;
    assert_eq!(location(&r), "/");
    let cookie = r.headers[header::SET_COOKIE].to_str().unwrap();
    for attribute in ["HttpOnly", "SameSite=Lax", "Path=/;", "Max-Age="] {
        assert!(cookie.contains(attribute), "{attribute} in {cookie}");
    }
    let s = session_of(&app, &r).await;
    let home = app.get("/", Some(&s)).await;
    assert!(home.html().contains("Signed in as reader") && home.html().contains("Sign out"));
    assert_eq!(app.get("/admin/api/models", Some(&s)).await.status, StatusCode::FORBIDDEN, "still not staff");
    assert_eq!(location(&app.get(SIGN_IN, Some(&s)).await), "/", "nothing to do here any more");

    // Another site cannot sign anyone out, a missing or wrong token cannot either.
    for (body, extra) in [
        (String::new(), &[][..]),
        ("csrf_token=wrong".into(), &[][..]),
        (format!("csrf_token={}", s.csrf), &[("origin", "http://evil.test")][..]),
    ] {
        let r = app.post_form(SIGN_OUT, body, Some(&s.cookie), extra).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert!(!r.headers.contains_key(header::SET_COOKIE));
    }
    assert_eq!(app.get(SIGN_OUT, Some(&s)).await.status, StatusCode::METHOD_NOT_ALLOWED, "no link signs out");
    assert!(app.get("/", Some(&s)).await.html().contains("Signed in as reader"));

    let r = app.post_form(SIGN_OUT, format!("csrf_token={}", s.csrf), Some(&s.cookie), &[]).await;
    assert_eq!(location(&r), "/");
    assert!(r.headers[header::SET_COOKIE].to_str().unwrap().contains("Max-Age=0"));
    assert_eq!(session::Entity::find().count(&app.db).await.unwrap(), 0, "ended on the server");
    assert!(!app.get("/", Some(&s)).await.html().contains("Signed in as"));
    // Without a session it only clears the cookie.
    assert_eq!(location(&app.post_form(SIGN_OUT, "", None, &[]).await), "/");

    for (event, count) in [("login", 1), ("logout", 1)] {
        let entries = events(&app, event).await;
        assert_eq!(entries.len(), count, "{event}");
        assert_eq!(entries[0].username, "reader");
    }
}

#[tokio::test]
async fn unknown_inactive_and_wrong_answers_are_the_same() {
    let app = TestApp::new().await;
    let id = reader(&app, "reader@example.com").await;
    let wrong = sign_in(&app, "reader", "not the password", "").await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(wrong.html().contains("The username or the password is not correct."));
    assert!(!wrong.html().contains("not the password") && !wrong.headers.contains_key(header::SET_COOKIE));

    let unknown = sign_in(&app, "nobody", "not the password", "").await;
    assert_eq!(unknown.html().replace("nobody", "reader"), wrong.html());
    let mut account = user::Entity::find_by_id(id).one(&app.db).await.unwrap().unwrap().into_active_model();
    account.is_active = Set(false);
    account.update(&app.db).await.unwrap();
    assert_eq!(sign_in(&app, "reader", PASSWORD, "").await.html(), wrong.html());
    assert_eq!(session::Entity::find().count(&app.db).await.unwrap(), 0);

    let blank = sign_in(&app, "", "", "").await;
    assert_eq!(blank.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(blank.html().contains("id=\"username-error\"") && blank.html().contains("id=\"password-error\""));
    let hostile = sign_in(&app, "\"><script>alert(1)</script>", "x", "").await;
    assert!(!hostile.html().contains("<script"));
}

#[tokio::test]
async fn sign_in_never_leads_to_another_site() {
    let app = TestApp::new().await;
    for (next, target) in [
        ("/posts/1?a=b#comments", "/posts/1?a=b#comments"),
        ("", "/"),
        ("https://evil.test/", "/"),
        ("//evil.test/", "/"),
        ("/\\evil.test/", "/"),
        ("/\t/evil.test/", "/"),
        ("/x\r\nSet-Cookie: a=b", "/"),
        ("javascript:alert(1)", "/"),
        // Not in circles, and not to a page that asks for a password again.
        ("/accounts/sign-in", "/"),
    ] {
        let r = app.post_form(
            SIGN_IN,
            form(&[("username", "admin"), ("password", PASSWORD), ("next", next)]),
            None,
            &[],
        );
        let r = r.await;
        assert_eq!(location(&r), target, "{next:?}");
        let page = app.get(&format!("{SIGN_IN}?next={}", enc(next)), None).await;
        let kept = hidden(&page, "next");
        assert!(
            kept.is_empty() || kept.starts_with("/posts/1") || kept == "/accounts/sign-in",
            "{next:?}: {kept}"
        );
        let s = session_of(&app, &r).await;
        let signed_in = app.get(&format!("{SIGN_IN}?next={}", enc(next)), Some(&s)).await;
        assert_eq!(location(&signed_in), target, "{next:?}");
    }
}

#[tokio::test]
async fn another_site_cannot_post_any_of_the_forms() {
    let app = TestApp::new().await;
    reader(&app, "reader@example.com").await;
    let credentials = form(&[("username", "reader"), ("password", PASSWORD)]);
    for (path, body) in [
        (SIGN_IN, credentials.as_str()),
        (CODE, "pending=x&code=123456"),
        (FORGOT, "email=reader%40example.com"),
        (RESET, "token=x&password=y&password_again=y"),
        (SIGN_OUT, ""),
    ] {
        for extra in [
            &[("origin", "http://evil.test")][..],
            &[("origin", "null")],
            &[("sec-fetch-site", "cross-site")],
        ] {
            let r = app.post_form(path, body.to_owned(), None, extra).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{path} {extra:?}");
        }
        let r = app.send_raw(Method::POST, path, "{}", "application/json").await;
        assert_eq!(r.status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{path}");
    }
    assert_eq!(session::Entity::find().count(&app.db).await.unwrap(), 0);
    no_mail(&app, 0).await;
}

/// The pages must not be a second chance for someone who used up the attempts of the admin's login, or the other way
/// round.
#[tokio::test]
async fn the_pages_and_the_admin_share_one_budget() {
    let app = TestApp::new().await;
    reader(&app, "reader@example.com").await;
    let limit = AdminConfig::default().login_attempts_per_user;
    for i in 0..limit {
        let status = if i % 2 == 0 {
            sign_in(&app, "reader", "wrong wrong wrong", "").await.status
        } else {
            app.login_as("reader", "wrong wrong wrong", "127.0.0.1:5555").await.status
        };
        assert!([StatusCode::UNPROCESSABLE_ENTITY, StatusCode::UNAUTHORIZED].contains(&status), "{status}");
    }
    let r = sign_in(&app, "reader", PASSWORD, "").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers.contains_key(header::RETRY_AFTER));
    let r = app.login_as("reader", PASSWORD, "10.0.0.9:1").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn two_factor_login_needs_its_code_here_too() {
    let app = TestApp::new().await;
    let id = reader(&app, "reader@example.com").await;
    totp::begin_enrolment(&app.db, id).await.unwrap().unwrap();
    let pending = totp::find(&app.db, id).await.unwrap().unwrap();
    let recovery = totp::activate(&app.db, &pending, 1).await.unwrap().unwrap();

    let r = sign_in(&app, "reader", PASSWORD, "/posts/7").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!r.headers.contains_key(header::SET_COOKIE), "the password alone is no session");
    assert_eq!(r.headers[header::CACHE_CONTROL], "no-store");
    let (token, next) = (hidden(&r, "pending"), hidden(&r, "next"));
    assert_eq!(next, "/posts/7");
    assert_eq!(session::Entity::find().count(&app.db).await.unwrap(), 0);

    let send = |pending: &str, code: &str| {
        let body = form(&[("pending", pending), ("code", code), ("next", &next)]);
        let app = &app;
        async move { app.post_form(CODE, body, None, &[]).await }
    };
    let wrong = send(&token, "000 000").await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(wrong.html().contains("This code is not correct.") && !wrong.html().contains("000 000"));
    assert_eq!(hidden(&wrong, "pending"), token, "another try is possible");

    let done = send(&token, &recovery[0].to_lowercase()).await;
    assert_eq!(location(&done), "/posts/7");
    let s = session_of(&app, &done).await;
    assert!(app.get("/", Some(&s)).await.html().contains("Signed in as reader"));

    // Used, invented or empty: start again. The way back is not lost.
    for stale in [token.as_str(), "cl_invented", ""] {
        let r = send(stale, &recovery[1]).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(r.html().contains("Please start again.") && r.html().contains("id=\"password\""));
        assert_eq!(hidden(&r, "next"), "/posts/7");
        assert!(!r.headers.contains_key(header::SET_COOKIE));
    }
    assert_eq!(location(&app.get(CODE, None).await), SIGN_IN);
}

// ----- the email address --------------------------------------------------------

#[tokio::test]
async fn the_own_address_needs_the_password_and_the_current_version() {
    let app = TestApp::new().await;
    let s = app.restricted_session("editor").await;
    let id = app.user_id("editor").await;
    let (_, old_link) = resets::create_reset(&app.db, id).await.unwrap();
    let url = "/admin/api/account/email";
    let body = json!({"current_password": PASSWORD, "email": " Ed@Example.com "});

    assert_eq!(
        app.send(Method::PUT, url, Some(body.clone()), None, &[]).await.status,
        StatusCode::UNAUTHORIZED
    );
    let r = app.send_cookie_only(Method::PUT, url, Some(body.clone()), &s.cookie, &[]).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "no CSRF token");
    let r = app.send(Method::PUT, url, Some(body.clone()), Some(&s), &[]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_REQUIRED);
    let r = app.send(Method::PUT, url, Some(body.clone()), Some(&s), &[("if-match", "\"00\"")]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED);
    let guess = json!({"current_password": "not my password", "email": "thief@evil.test"});
    let r = app.write_fresh_from("/admin/api/account", url, guess, &s).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "a stolen session is not enough");
    for bad in
        [json!({"current_password": PASSWORD}), json!({"current_password": PASSWORD, "email": "nonsense"})]
    {
        let r = app.write_fresh_from("/admin/api/account", url, bad, &s).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{:?}", r.body);
    }
    assert_eq!(app.get("/admin/api/account", Some(&s)).await.body["email"], json!(null));

    let r = app.write_fresh_from("/admin/api/account", url, body, &s).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    assert_eq!(app.get("/admin/api/account", Some(&s)).await.body["email"], "ed@example.com");
    let entry = events(&app, "email_changed").await.pop().unwrap();
    assert_eq!((entry.username.as_str(), entry.record_id), ("editor", Some(i64::from(id))));
    // Links from before went to somebody else's mailbox, for all we know.
    let r = reset(&app, &old_link, NEW_PASSWORD, NEW_PASSWORD).await;
    assert!(r.html().contains("This link does not work"));

    let remove = json!({"current_password": PASSWORD, "email": null});
    let r = app.write_fresh_from("/admin/api/account", url, remove, &s).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(app.get("/admin/api/account", Some(&s)).await.body["email"], json!(null));
}

#[tokio::test]
async fn superusers_manage_addresses_and_an_address_has_one_owner() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let new = |name: &str, email: &str| json!({"username": name, "password": PASSWORD, "email": email});
    let r = app.post("/admin/api/users", new("ann", "Ann@example.com"), Some(&admin)).await;
    assert_eq!((r.status, &r.body["email"]), (StatusCode::CREATED, &json!("ann@example.com")));
    for email in ["ANN@example.com", "nonsense", "a@example.com\r\nBcc: b@example.com"] {
        let r = app.post("/admin/api/users", new("ben", email), Some(&admin)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{email:?}");
    }
    let ben = json!({"username": "ben", "password": PASSWORD});
    assert_eq!(
        app.post("/admin/api/users", ben, Some(&admin)).await.status,
        StatusCode::CREATED,
        "nothing left"
    );

    let (ann, ben) = (app.user_id("ann").await, app.user_id("ben").await);
    let url = |id: i32| format!("/admin/api/users/{id}");
    let put = |id: i32, extra: serde_json::Value| {
        let mut body = json!({"is_active": true, "grants": []});
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let (app, admin) = (&app, &admin);
        async move { app.write_fresh(Method::PUT, &url(id), Some(body), admin).await }
    };
    assert_eq!(put(ben, json!({"email": "ann@example.com"})).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(put(ann, json!({})).await.body["email"], "ann@example.com", "left out: unchanged");
    assert_eq!(put(ann, json!({"email": null})).await.body["email"], json!(null));
    assert_eq!(put(ben, json!({"email": "ann@example.com"})).await.body["email"], "ann@example.com");

    // Others can neither read nor write addresses.
    let editor = app.restricted_session("editor").await;
    assert_eq!(app.get(&url(ben), Some(&editor)).await.status, StatusCode::FORBIDDEN);
    let body = json!({"is_active": true, "grants": [], "email": "thief@evil.test"});
    let r = app.send(Method::PUT, &url(ben), Some(body), Some(&editor), &[("if-match", "\"00\"")]).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // The index decides, not the check before it.
    let direct =
        user::ActiveModel { id: Set(ann), email: Set(Some("ann@example.com".into())), ..Default::default() };
    assert!(direct.update(&app.db).await.is_err());
    assert!(matches!(auth::set_email(&app.db, 999_999, None).await, Err(AuthError::NoSuchUser)));
}

// ----- password recovery ----------------------------------------------------------

#[tokio::test]
async fn a_mailed_link_sets_a_new_password_once() {
    let app = TestApp::new().await;
    let id = reader(&app, "reader@example.com").await;
    let old = session_of(&app, &sign_in(&app, "reader", PASSWORD, "").await).await;

    // Whatever host the request claims, the link leads to the configured one.
    let r = app
        .post_form(
            FORGOT,
            "email=+READER%40example.com+",
            None,
            &[("x-forwarded-host", "evil.test"), ("forwarded", "host=evil.test")],
        )
        .await;
    assert_eq!(location(&r), format!("{FORGOT}?sent=1"));
    let mail = mails(&app, 1).await.remove(0);
    assert_eq!(mail.to().iter().map(|m| m.address()).collect::<Vec<_>>(), ["reader@example.com"]);
    let text = mail.text().unwrap();
    assert!(text.contains("reader") && !text.contains("localhost") && !text.contains("evil"), "{text}");
    let token = token_in(&mail);
    let row =
        resets::Entity::find().filter(resets::Column::UserId.eq(id)).one(&app.db).await.unwrap().unwrap();
    assert_ne!(row.token_hash, token, "stored as a hash");
    let entry = events(&app, "reset_token_requested").await.pop().unwrap();
    assert!(!format!("{entry:?}").contains(&token) && !format!("{entry:?}").contains("example.com"));

    let page = app.get(&format!("{RESET}?token={token}"), None).await;
    assert_eq!((page.status, hidden(&page, "token")), (StatusCode::OK, token.clone()));
    assert_eq!(page.headers["referrer-policy"], "strict-origin", "the address holds the token");
    assert_eq!(page.headers[header::CACHE_CONTROL], "no-store");
    assert!(
        resets::find_by_presented(&app.db, &token).await.unwrap().unwrap().used_at.is_none(),
        "looking is free"
    );

    // Mistakes do not use the link up, and no password comes back.
    for (password, again, message) in [
        ("short", "short", "at least 12"),
        (NEW_PASSWORD, "something else entirely", "not the same"),
        ("", "", "may not be blank"),
    ] {
        let r = reset(&app, &token, password, again).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(r.html().contains(message), "{}", r.html());
        assert!(!r.html().contains(NEW_PASSWORD) && !r.html().contains("something else"));
        assert_eq!(hidden(&r, "token"), token);
    }

    let r = reset(&app, &token, NEW_PASSWORD, NEW_PASSWORD).await;
    assert_eq!(location(&r), "/accounts/sign-in?password_changed=1");
    assert!(!r.headers.contains_key(header::SET_COOKIE), "nobody is signed in by a link");
    assert!(app.get(location(&r), None).await.html().contains("Your password was changed."));
    assert!(!app.get("/", Some(&old)).await.html().contains("Signed in as"), "old sessions end");
    assert_eq!(sign_in(&app, "reader", PASSWORD, "").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(location(&sign_in(&app, "reader", NEW_PASSWORD, "").await), "/");

    let used = reset(&app, &token, "yet another password", "yet another password").await;
    assert_eq!(used.status, StatusCode::UNPROCESSABLE_ENTITY);
    let invented = reset(&app, &format!("cr_{}", "x".repeat(43)), NEW_PASSWORD, NEW_PASSWORD).await;
    assert!(invented.html().contains("This link does not work"));
    let without = |r: &Resp| r.html().replace(&hidden(r, "token"), "");
    assert_eq!(without(&used), without(&invented), "used and unknown look alike");
}

#[tokio::test]
async fn asking_for_a_link_does_not_tell_who_has_an_account() {
    let app = TestApp::new().await;
    let id = reader(&app, "reader@example.com").await;
    auth::create_user(&app.db, "gone", PASSWORD, false, false).await.unwrap();
    let gone = app.user_id("gone").await;
    auth::set_email(&app.db, gone, Some("gone@example.com")).await.unwrap();
    let mut account = user::Entity::find_by_id(gone).one(&app.db).await.unwrap().unwrap().into_active_model();
    account.is_active = Set(false);
    account.update(&app.db).await.unwrap();

    let known = forgot(&app, "reader@example.com", &[]).await;
    mails(&app, 1).await;
    for email in ["nobody@example.com", "gone@example.com"] {
        let r = forgot(&app, email, &[]).await;
        assert_eq!((r.status, r.html(), &r.headers), (known.status, known.html(), &known.headers), "{email}");
    }
    no_mail(&app, 1).await;
    assert_eq!(resets::Entity::find().filter(resets::Column::UserId.ne(id)).count(&app.db).await.unwrap(), 0);
    assert_eq!(events(&app, "reset_token_requested").await.len(), 1);

    for bad in ["nonsense", "", "a@example.com\r\nBcc: b@example.com", "a@example.com,b@example.com"] {
        let r = forgot(&app, bad, &[]).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad:?}");
        assert!(r.html().contains("id=\"email-error\""));
    }
    no_mail(&app, 1).await;
}

#[tokio::test]
async fn a_mailbox_cannot_be_flooded_and_the_limit_tells_nothing() {
    let app = TestApp::new().await;
    reader(&app, "reader@example.com").await;
    let limit = AdminConfig::default().login_attempts_per_user;
    let mut answers = vec![];
    for email in ["reader@example.com", "nobody@example.com"] {
        let mut statuses = vec![];
        for i in 0..limit + 2 {
            // From many addresses, and in other spellings.
            let ip = format!("10.0.{}.{i}:1", email.len());
            let email = if i % 2 == 0 { email.to_uppercase() } else { email.to_owned() };
            statuses.push(forgot(&app, &email, &[("x-test-ip", &ip)]).await.status);
        }
        answers.push(statuses);
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(
        answers[0][limit - 1..],
        [StatusCode::SEE_OTHER, StatusCode::TOO_MANY_REQUESTS, StatusCode::TOO_MANY_REQUESTS]
    );
    mails(&app, limit).await;
    no_mail(&app, limit).await;

    // One client asking for many addresses is stopped as well.
    let limit = AdminConfig::default().login_attempts_per_ip;
    for i in 0..limit {
        let r = forgot(&app, &format!("n{i}@example.com"), &[("x-test-ip", "10.9.9.9:1")]).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER);
    }
    let r = forgot(&app, "one-more@example.com", &[("x-test-ip", "10.9.9.9:1")]).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_strangers_request_does_not_disable_a_link_but_a_new_password_does() {
    let app = TestApp::new().await;
    let id = reader(&app, "reader@example.com").await;
    let (_, from_admin) = resets::create_reset(&app.db, id).await.unwrap();
    forgot(&app, "reader@example.com", &[]).await;
    mails(&app, 1).await;
    forgot(&app, "reader@example.com", &[]).await;
    let sent = mails(&app, 2).await;
    let (first, second) = (token_in(&sent[0]), token_in(&sent[1]));

    // The administrator's token works on the page too.
    assert_eq!(
        location(&reset(&app, &from_admin, NEW_PASSWORD, NEW_PASSWORD).await),
        "/accounts/sign-in?password_changed=1"
    );
    for old in [&first, &second] {
        let r = reset(&app, old, "yet another password", "yet another password").await;
        assert!(r.html().contains("This link does not work"));
    }

    // Changed by a superuser: the same.
    forgot(&app, "reader@example.com", &[]).await;
    let third = token_in(&mails(&app, 3).await[2]);
    let admin = app.login().await;
    let url = format!("/admin/api/users/{id}");
    let r = app
        .write_fresh_from(&url, &format!("{url}/password"), json!({"new_password": PASSWORD}), &admin)
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(reset(&app, &third, NEW_PASSWORD, NEW_PASSWORD).await.html().contains("This link does not work"));
    assert_eq!(location(&sign_in(&app, "reader", PASSWORD, "").await), "/");
}

/// Two links of one account at the same moment: neither hangs nor fails, and exactly one of them counts.
#[tokio::test]
async fn two_links_used_together_have_one_winner() {
    let app = TestApp::new().await;
    let id = reader(&app, "reader@example.com").await;
    let (_, a) = resets::add_reset(&app.db, id).await.unwrap();
    let (_, b) = resets::add_reset(&app.db, id).await.unwrap();
    let (first, second) = tokio::join!(
        reset(&app, &a, "password of the first", "password of the first"),
        reset(&app, &b, "password of the second", "password of the second"),
    );
    let mut statuses = [first.status, second.status];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::SEE_OTHER, StatusCode::UNPROCESSABLE_ENTITY]);
}

/// A link proves that someone reads the mailbox, not that they have the second factor.
#[tokio::test]
async fn a_link_does_not_bypass_two_factor_login() {
    let app = TestApp::new().await;
    let id = reader(&app, "reader@example.com").await;
    totp::begin_enrolment(&app.db, id).await.unwrap().unwrap();
    let pending = totp::find(&app.db, id).await.unwrap().unwrap();
    totp::activate(&app.db, &pending, 1).await.unwrap().unwrap();
    forgot(&app, "reader@example.com", &[]).await;
    let token = token_in(&mails(&app, 1).await[0]);
    assert_eq!(reset(&app, &token, NEW_PASSWORD, NEW_PASSWORD).await.status, StatusCode::SEE_OTHER);
    let r = sign_in(&app, "reader", NEW_PASSWORD, "").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!r.headers.contains_key(header::SET_COOKIE) && r.html().contains("id=\"code\""));
}

#[tokio::test]
async fn without_a_mail_server_nothing_is_offered() {
    let app = TestApp::new().await;
    let router = blog::router(app.db.clone(), AdminConfig::default(), &Default::default(), None);
    let app = TestApp { router, ..app };
    assert_eq!(app.get(FORGOT, None).await.status, StatusCode::NOT_FOUND);
    assert!(!app.get(SIGN_IN, None).await.html().contains("forgot-password"));
    // For tokens that an administrator hands out.
    let page = app.get(RESET, None).await;
    assert!(page.html().contains("<label for=\"token\">"));
}

/// The narrow default cookie path would set a session that no page can see.
#[tokio::test]
async fn the_cookie_path_is_checked_at_startup() {
    let app = TestApp::new().await;
    let site = caravel_admin::AdminSite::new(app.db.clone(), AdminConfig::default());
    assert!(matches!(site.accounts(), Err(caravel_admin::AccountsError::CookiePath(p)) if p == "/admin"));
}
