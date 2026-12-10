//! Authentication, authorization, CSRF, rate limiting and header tests.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use caravel_admin::permissions::{self, Action};
use caravel_admin::{AdminConfig, auth};
use common::{PASSWORD, TestApp};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, IntoActiveModel, QueryFilter};
use serde_json::json;

const POSTS: &str = "/admin/api/models/posts/records";

#[tokio::test]
async fn unauthenticated_requests_are_rejected_everywhere() {
    let app = TestApp::new().await;
    let reqs = [
        (Method::GET, "/admin/api/session"),
        (Method::GET, "/admin/api/models"),
        (Method::GET, "/admin/api/models/posts"),
        (Method::GET, POSTS),
        (Method::POST, POSTS),
        (Method::GET, "/admin/api/models/posts/records/1"),
        (Method::PUT, "/admin/api/models/posts/records/1"),
        (Method::PATCH, "/admin/api/models/posts/records/1"),
        (Method::DELETE, "/admin/api/models/posts/records/1"),
        (Method::POST, "/admin/api/logout"),
    ];
    for (m, uri) in reqs {
        let body = (m != Method::GET && m != Method::DELETE).then(|| json!({}));
        let r = app.send(m.clone(), uri, body, None, &[]).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {uri}");
        assert_eq!(r.body["error"]["code"], "unauthorized");
    }
    // Garbage / forged cookies.
    for cookie in
        ["caravel_admin_session=", "caravel_admin_session=deadbeef", "caravel_admin_session=' OR 1=1 --"]
    {
        let r = app.send(Method::GET, POSTS, None, None, &[("cookie", cookie)]).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie}");
    }
}

#[tokio::test]
async fn relation_lookup_and_metadata_respect_target_view_grants() {
    let app = common::related::app().await;
    let admin = app.login().await;
    let id =
        app.post("/admin/api/models/authors/records", json!({"name": "Ada"}), Some(&admin)).await.body["id"]
            .as_i64()
            .unwrap();
    let url = format!("/admin/api/models/authors/choices?ids={id}");
    assert_eq!(app.get(&url, None).await.status, StatusCode::UNAUTHORIZED);
    let user = app.restricted_session("reader").await;
    permissions::grant(&app.db, "reader", "books", &[Action::View]).await.unwrap();
    assert_eq!(app.get(&url, Some(&user)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        app.get("/admin/api/models/authors/choices?ids=bad", Some(&user)).await.status,
        StatusCode::NOT_FOUND
    );
    let meta = app.get("/admin/api/models/books", Some(&user)).await;
    assert_eq!(meta.status, StatusCode::OK);
    let fk = meta.body["fields"].as_array().unwrap().iter().find(|f| f["name"] == "author_id").unwrap();
    assert_eq!(fk["foreign_key"], serde_json::Value::Null);
    let list = app.get("/admin/api/models", Some(&user)).await;
    assert_eq!(list.body["models"].as_array().unwrap().len(), 1);
    assert_eq!(
        list.body["models"][0]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == "author_id")
            .unwrap()["foreign_key"],
        serde_json::Value::Null
    );
    assert_eq!(
        app.post("/admin/api/models/books/records", json!({"title": "No", "author_id": id}), Some(&user))
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    permissions::grant(&app.db, "reader", "authors", &[Action::View]).await.unwrap();
    assert_eq!(app.get(&url, Some(&user)).await.body[0]["name"], "Ada");
    assert_eq!(
        app.get("/admin/api/models/books", Some(&user)).await.body["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == "author_id")
            .unwrap()["foreign_key"]["model"],
        "authors"
    );
    assert_eq!(
        app.get("/admin/api/models/nope/choices?ids=1", Some(&user)).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn login_logout_and_session_cookie_attributes() {
    let app = TestApp::new().await;
    let r = app.login_as("admin", PASSWORD, "10.0.0.1:1").await;
    assert_eq!(r.status, StatusCode::OK);
    let cookie = r.headers.get(header::SET_COOKIE).unwrap().to_str().unwrap().to_owned();
    // The blog widens the cookie to `/` so the REST API (/api/v1) accepts the same session; the framework default is /admin.
    for attr in ["HttpOnly", "SameSite=Strict", "Path=/;", "Max-Age="] {
        assert!(cookie.contains(attr), "{cookie}");
    }
    assert!(!cookie.contains("Secure"), "plain-HTTP localhost default");

    let s = app.login().await;
    assert_eq!(app.get("/admin/api/session", Some(&s)).await.body["user"]["username"], "admin");

    let r = app.send(Method::POST, "/admin/api/logout", None, Some(&s), &[]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(r.headers.get(header::SET_COOKIE).unwrap().to_str().unwrap().contains("Max-Age=0"));
    // The session is dead server-side, not merely cleared in the browser.
    assert_eq!(app.get("/admin/api/session", Some(&s)).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn secure_flag_when_configured() {
    let app = TestApp::with_config(AdminConfig { secure_cookies: true, ..Default::default() }).await;
    let r = app.login_as("admin", PASSWORD, "10.0.0.1:1").await;
    assert!(r.headers.get(header::SET_COOKIE).unwrap().to_str().unwrap().contains("; Secure"));
}

#[tokio::test]
async fn bad_credentials_get_one_generic_answer() {
    let app = TestApp::new().await;
    let wrong = app.login_as("admin", "wrong password!!", "10.0.0.2:1").await;
    let unknown = app.login_as("nobody", "wrong password!!", "10.0.0.3:1").await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.body, unknown.body, "no user enumeration");
    assert!(wrong.headers.get(header::SET_COOKIE).is_none());

    // Deactivated users cannot log in or keep sessions.
    let s = app.login().await;
    let u = auth::user::Entity::find().one(&app.db).await.unwrap().unwrap();
    let mut a = u.into_active_model();
    a.is_active = Set(false);
    a.update(&app.db).await.unwrap();
    assert_eq!(app.get("/admin/api/session", Some(&s)).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.login_as("admin", PASSWORD, "10.0.0.4:1").await.status, StatusCode::UNAUTHORIZED);

    // Oversized password: rejected quickly, no hashing of megabytes.
    let big = "x".repeat(100_000);
    assert_eq!(app.login_as("admin", &big, "10.0.0.5:1").await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn passwords_are_stored_as_argon2id() {
    let app = TestApp::new().await;
    let u = auth::user::Entity::find().one(&app.db).await.unwrap().unwrap();
    assert!(u.password_hash.starts_with("$argon2id$"), "{}", u.password_hash);
    assert!(!u.password_hash.contains(PASSWORD));
    assert!(auth::verify_password(PASSWORD, &u.password_hash));
    assert!(!auth::verify_password("nope", &u.password_hash));
    assert!(!auth::verify_password(PASSWORD, "garbage"));

    // Only a hash of the session token is stored.
    let s = app.login().await;
    let token = s.cookie.split_once('=').unwrap().1;
    let rows = auth::session::Entity::find().all(&app.db).await.unwrap();
    assert!(rows.iter().all(|r| r.token_hash != token && r.token_hash.len() == 64));
}

#[tokio::test]
async fn account_creation_rules() {
    let app = TestApp::new().await;
    for (u, p) in [
        ("", "long enough password"),
        ("bad name", "long enough password"),
        ("ok", "short"),
        ("same-name-123", "same-name-123"),
    ] {
        assert!(auth::create_admin_user(&app.db, u, p).await.is_err(), "{u:?}");
    }
    assert!(matches!(
        auth::create_admin_user(&app.db, "admin", "another long password").await,
        Err(auth::AuthError::Duplicate)
    ));
    // No default credentials exist on a fresh database.
    let fresh = caravel_orm::testing::TestDatabase::new().await;
    let db = fresh.db.clone();
    <blog::migrator::Migrator as sea_orm_migration::MigratorTrait>::up(&db, None).await.unwrap();
    use sea_orm::PaginatorTrait;
    assert_eq!(auth::user::Entity::find().count(&db).await.unwrap(), 0);
}

#[tokio::test]
async fn csrf_is_required_for_every_state_changing_request() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let created = app.post(POSTS, json!({"title": "t", "content": "c", "published": true}), Some(&s)).await;
    let id = created.body["id"].as_i64().unwrap();
    let item = format!("{POSTS}/{id}");
    let payload = json!({"title": "t", "content": "c", "published": true});

    let wrong = common::Session { cookie: s.cookie.clone(), csrf: "0".repeat(64) };
    for (m, uri) in [
        (Method::POST, POSTS.to_owned()),
        (Method::PUT, item.clone()),
        (Method::PATCH, item.clone()),
        (Method::DELETE, item.clone()),
        (Method::POST, "/admin/api/logout".to_owned()),
    ] {
        let body = (m != Method::DELETE && !uri.ends_with("logout")).then(|| payload.clone());
        let r = app.send(m.clone(), &uri, body.clone(), Some(&wrong), &[]).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "wrong token: {m} {uri}");
        let r = app.send_cookie_only(m.clone(), &uri, body, &s.cookie, &[]).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "missing token: {m} {uri}");
    }
    // Nothing was modified or deleted; the session survived the failed logout.
    let r = app.get(&item, Some(&s)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(app.get("/admin/api/session", Some(&s)).await.status, StatusCode::OK);

    // CSRF tokens are per session.
    let s2 = app.login().await;
    assert_ne!(s.csrf, s2.csrf);
    let swapped = common::Session { cookie: s.cookie.clone(), csrf: s2.csrf.clone() };
    assert_eq!(
        app.send(Method::DELETE, &item, None, Some(&swapped), &[]).await.status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn cross_origin_requests_are_rejected() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let p = json!({"title": "t", "content": "c", "published": true});
    let evil = [("origin", "http://evil.example")];
    assert_eq!(
        app.send(Method::POST, POSTS, Some(p.clone()), Some(&s), &evil).await.status,
        StatusCode::FORBIDDEN
    );
    let same = [("origin", "http://localhost:8000")];
    assert_eq!(
        app.send(Method::POST, POSTS, Some(p.clone()), Some(&s), &same).await.status,
        StatusCode::CREATED
    );
    // Login is origin-checked too (login CSRF).
    let r = app
        .send(
            Method::POST,
            "/admin/api/login",
            Some(json!({"username":"admin","password":PASSWORD})),
            None,
            &evil,
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // JSON content type is mandatory (blocks form-based cross-site posts).
    let r = app
        .send_raw(
            Method::POST,
            "/admin/api/login",
            "username=admin&password=x",
            "application/x-www-form-urlencoded",
        )
        .await;
    assert_eq!(r.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn login_is_rate_limited_per_user_and_per_ip() {
    let cfg = AdminConfig {
        login_attempts_per_user: 3,
        login_attempts_per_ip: 6,
        login_window: Duration::from_secs(600),
        ..Default::default()
    };
    let app = TestApp::with_config(cfg).await;

    // Per user, even when the attacker rotates source addresses.
    for i in 0..3 {
        let r = app.login_as("admin", "wrong password!!", &format!("10.1.0.{i}:1")).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let r = app.login_as("admin", PASSWORD, "10.1.0.9:1").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "correct password is refused while locked");
    assert!(r.headers.contains_key(header::RETRY_AFTER));

    // Per IP, even when the attacker rotates usernames.
    for i in 0..6 {
        let r = app.login_as(&format!("user{i}"), "wrong password!!", "10.2.0.1:1").await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "attempt {i}");
    }
    assert_eq!(app.login_as("user9", "x", "10.2.0.1:1").await.status, StatusCode::TOO_MANY_REQUESTS);
    // Other addresses are unaffected.
    assert_eq!(app.login_as("someone", "x", "10.3.0.1:1").await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn sessions_expire_server_side() {
    let app = TestApp::new().await;
    let s = app.login().await;
    assert_eq!(app.get(POSTS, Some(&s)).await.status, StatusCode::OK);

    // Idle timeout.
    let row = auth::session::Entity::find().one(&app.db).await.unwrap().unwrap();
    let mut a = row.clone().into_active_model();
    a.last_seen_at = Set(row.last_seen_at - 3 * 3600);
    a.update(&app.db).await.unwrap();
    assert_eq!(app.get(POSTS, Some(&s)).await.status, StatusCode::UNAUTHORIZED);
    assert!(
        auth::session::Entity::find()
            .filter(auth::session::Column::Id.eq(row.id))
            .one(&app.db)
            .await
            .unwrap()
            .is_none()
    );

    // Absolute lifetime.
    let s = app.login().await;
    let row = auth::session::Entity::find().one(&app.db).await.unwrap().unwrap();
    let mut a = row.into_active_model();
    a.expires_at = Set(1);
    a.update(&app.db).await.unwrap();
    assert_eq!(app.get(POSTS, Some(&s)).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn security_headers_on_every_response() {
    let app = TestApp::new().await;
    let s = app.login().await;
    for uri in ["/admin/api/models", "/admin/api/nonexistent", "/admin/", "/api/posts"] {
        let r = app.get(uri, Some(&s)).await;
        for h in ["content-security-policy", "x-content-type-options", "x-frame-options", "referrer-policy"] {
            assert!(r.headers.contains_key(h), "{uri} lacks {h}");
        }
        assert!(r.headers["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"));
    }
}

#[tokio::test]
async fn oversized_bodies_are_refused() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let big = json!({"title": "t", "content": "x".repeat(2 * 1024 * 1024), "published": true});
    let r = app.post(POSTS, big, Some(&s)).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn huge_usernames_cannot_bloat_the_rate_limiter() {
    let app = TestApp::new().await;
    // 500 KB username: must be answered normally (401), counted under a bounded key.
    let long = "u".repeat(500_000);
    let r = app.login_as(&long, "wrong password!!", "10.9.0.1:1").await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    // Same first 150 chars share one bucket, so rotating the tail does not evade the per-user limit.
    let base = "v".repeat(150);
    for i in 0..5 {
        let r = app.login_as(&format!("{base}{i}"), "wrong password!!", &format!("10.9.1.{i}:1")).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "attempt {i}");
    }
    let r = app.login_as(&format!("{base}x"), "wrong password!!", "10.9.2.1:1").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
}
