//! The optional second factor (M4-06, ADR-0021) through the real router, on SQLite and PostgreSQL.
//!
//! The contract under test: enrolment needs the password and one valid code; login is then two steps, and the state
//! between them grants nothing; a code, a recovery code and that state each work once, also under concurrency and
//! across two server instances; guessing is bounded per account however often the login is restarted; password changes
//! never remove the second factor.

mod common;

use std::collections::HashSet;
use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use caravel_admin::audit::entity as audit_log;
use caravel_admin::totp::{challenge, enrolment, recovery_code};
use caravel_admin::{AdminConfig, auth, totp};
use common::{PASSWORD, Resp, Session, TestApp};
use http_body_util::BodyExt;
use sea_orm::sea_query::Expr;
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder};
use serde_json::{Value, json};
use tower::ServiceExt;

const TOTP: &str = "/admin/api/account/totp";
const ACCOUNT: &str = "/admin/api/account";
const SECOND_STEP: &str = "/admin/api/login/totp";
const NEW_PASSWORD: &str = "a new strong password";

/// Limits high enough to stay out of the way of tests about something else.
fn roomy() -> AdminConfig {
    let mut config = AdminConfig::default();
    config.login_attempts_per_user = 1000;
    config.login_attempts_per_ip = 1000;
    config
}

/// The code of the time step `offset` steps from now, as an authenticator app computes it.
fn code(secret: &str, offset: i64) -> String {
    let secret = totp_rs::Secret::try_from_base32(secret).unwrap();
    let app = totp_rs::Builder::new().with_secret(secret).build().unwrap();
    app.generate(u64::try_from(auth::now() + offset * totp::STEP_SECS).unwrap()).to_string()
}

/// Six digits that are right for none of the accepted steps.
fn wrong_code(secret: &str) -> String {
    let near: HashSet<String> = (-3..=3).map(|o| code(secret, o)).collect();
    (0..).map(|n| format!("{n:06}")).find(|c| !near.contains(c)).unwrap()
}

struct Enrolled {
    session: Session,
    secret: String,
    recovery: Vec<String>,
    /// The code that confirmed the enrolment, so it is used up.
    used: String,
}

/// Enable the second factor for the owner of `s` through the API.
async fn enable(app: &TestApp, s: &Session) -> Enrolled {
    let started = app.post(TOTP, json!({"current_password": PASSWORD}), Some(s)).await;
    assert_eq!(started.status, StatusCode::CREATED, "{:?}", started.body);
    let secret = started.body["secret"].as_str().unwrap().to_owned();
    let tag = started.headers[header::ETAG].to_str().unwrap().to_owned();
    let used = code(&secret, 0);
    let done = confirm(app, s, &used, &tag).await;
    assert_eq!(done.status, StatusCode::OK, "{:?}", done.body);
    let recovery = strings(&done.body["recovery_codes"]);
    Enrolled { session: s.clone(), secret, recovery, used }
}

async fn confirm(app: &TestApp, s: &Session, code: &str, etag: &str) -> Resp {
    app.send(Method::PUT, TOTP, Some(json!({"code": code})), Some(s), &[("if-match", etag)]).await
}

fn keys(v: &Value) -> HashSet<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_owned()).collect()
}

/// As if the last accepted code was long ago, so that a test can log in again within the same 30 seconds.
async fn time_passes(app: &TestApp) {
    enrolment::Entity::update_many()
        .col_expr(enrolment::Column::LastStep, Expr::value(1_i64))
        .exec(&app.db)
        .await
        .unwrap();
}

/// The first login step; returns the challenge.
async fn password_step(app: &TestApp, username: &str, ip: &str) -> String {
    let r = app.login_as(username, PASSWORD, ip).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{:?}", r.body);
    r.body["challenge"].as_str().unwrap().to_owned()
}

/// The second login step, on any instance.
async fn second_step(router: &Router, body: Value, ip: &str) -> Resp {
    post_json(router, SECOND_STEP, body, ip).await
}

async fn post_json(router: &Router, uri: &str, body: Value, ip: &str) -> Resp {
    let mut req = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::HOST, "localhost:8000")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(ip.parse::<SocketAddr>().unwrap()));
    let (parts, body) = router.clone().oneshot(req).await.unwrap().into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    Resp { status: parts.status, headers: parts.headers, body: serde_json::from_slice(&bytes).unwrap() }
}

async fn with_code(app: &TestApp, challenge: &str, code: &str) -> Resp {
    second_step(&app.router, json!({"challenge": challenge, "code": code}), "10.0.0.1:1").await
}

fn session_of(r: &Resp) -> Session {
    let cookie = r.headers[header::SET_COOKIE].to_str().unwrap();
    Session {
        cookie: cookie.split(';').next().unwrap().to_owned(),
        csrf: r.body["csrf_token"].as_str().unwrap().to_owned(),
    }
}

/// `(event, detail)` of every audit entry of `username`, oldest first.
async fn events(app: &TestApp, username: &str) -> Vec<(String, Option<Value>)> {
    audit_log::Entity::find()
        .filter(audit_log::Column::Username.eq(username))
        .order_by_asc(audit_log::Column::Id)
        .all(&app.db)
        .await
        .unwrap()
        .into_iter()
        .map(|e| (e.event, e.detail.map(|d| serde_json::from_str(&d).unwrap())))
        .collect()
}

async fn names(app: &TestApp, username: &str) -> Vec<String> {
    events(app, username).await.into_iter().map(|(e, _)| e).collect()
}

async fn disable(app: &TestApp, s: &Session, body: Value) -> Resp {
    app.write_fresh(Method::DELETE, TOTP, Some(body), s).await
}

// ----- enrolment ------------------------------------------------------------

#[tokio::test]
async fn enrolment_needs_the_password_and_one_valid_code() {
    let app = TestApp::with_config(roomy()).await;
    let s = app.login().await;
    let other = app.login().await;
    let off = app.get(TOTP, Some(&s)).await;
    assert_eq!(off.body, json!({"enabled": false, "enabled_at": null, "recovery_codes_remaining": 0}));

    // A session alone cannot start it.
    let refused = app.post(TOTP, json!({"current_password": "wrong password!!"}), Some(&s)).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(app.post(TOTP, json!({}), Some(&s)).await.status, StatusCode::BAD_REQUEST);
    assert!(enrolment::Entity::find().one(&app.db).await.unwrap().is_none());

    let started = app.post(TOTP, json!({"current_password": PASSWORD}), Some(&s)).await;
    assert_eq!(started.status, StatusCode::CREATED);
    let secret = started.body["secret"].as_str().unwrap().to_owned();
    assert_eq!(
        started.body["otpauth_uri"],
        format!(
            "otpauth://totp/Caravel:admin?secret={secret}&issuer=Caravel&algorithm=SHA1&digits=6&period=30"
        )
    );
    assert!(started.body["qr"]["path"].as_str().unwrap().starts_with("M0 0h1"));
    let first_tag = started.headers[header::ETAG].to_str().unwrap().to_owned();

    // Not active yet: the password is still enough.
    assert_eq!(app.get(TOTP, Some(&s)).await.body["enabled"], false);
    assert_eq!(app.login_as("admin", PASSWORD, "10.0.0.1:1").await.status, StatusCode::OK);

    // A second start replaces the secret; the first one is then a stale version.
    let restarted = app.post(TOTP, json!({"current_password": PASSWORD}), Some(&s)).await;
    let first_secret = secret;
    let secret = restarted.body["secret"].as_str().unwrap().to_owned();
    let tag = restarted.headers[header::ETAG].to_str().unwrap().to_owned();
    assert_ne!(first_secret, secret);
    assert_eq!(
        confirm(&app, &s, &code(&first_secret, 0), &first_tag).await.status,
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(confirm(&app, &s, &code(&first_secret, 0), &tag).await.status, StatusCode::FORBIDDEN);
    assert_eq!(confirm(&app, &s, &wrong_code(&secret), &tag).await.status, StatusCode::FORBIDDEN);
    let unconditional =
        app.send(Method::PUT, TOTP, Some(json!({"code": code(&secret, 0)})), Some(&s), &[]).await;
    assert_eq!(unconditional.status, StatusCode::PRECONDITION_REQUIRED);
    assert_eq!(app.get(TOTP, Some(&s)).await.body["enabled"], false);

    let done = confirm(&app, &s, &code(&secret, 0), &tag).await;
    assert_eq!(done.status, StatusCode::OK, "{:?}", done.body);
    let recovery = strings(&done.body["recovery_codes"]);
    assert_eq!(recovery.iter().collect::<HashSet<_>>().len(), 10);
    assert!(recovery.iter().all(|c| c.len() == 19 && c.matches('-').count() == 3), "{recovery:?}");

    // The recovery codes are stored hashed; the secret and the codes are never shown again.
    let stored = recovery_code::Entity::find().all(&app.db).await.unwrap();
    let hashes: HashSet<_> = recovery.iter().map(|c| auth::hash_token(&c.replace('-', ""))).collect();
    assert_eq!(stored.into_iter().map(|r| r.code_hash).collect::<HashSet<_>>(), hashes);
    let status = app.get(TOTP, Some(&s)).await;
    assert_eq!(status.body["enabled"], true);
    assert_eq!(status.body["recovery_codes_remaining"], 10);
    for body in [&status.body, &app.get(ACCOUNT, Some(&s)).await.body] {
        assert!(!body.to_string().contains(&secret) && body.get("recovery_codes").is_none(), "{body}");
    }
    assert_eq!(app.get(ACCOUNT, Some(&s)).await.body["totp_enabled"], true);

    // Sessions opened with the password alone end, except the one that enabled it.
    assert_eq!(app.get(ACCOUNT, Some(&other)).await.status, StatusCode::UNAUTHORIZED);

    // An active secret cannot be replaced or confirmed again.
    let again = app.post(TOTP, json!({"current_password": PASSWORD}), Some(&s)).await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    let current = status.headers[header::ETAG].to_str().unwrap();
    assert_eq!(confirm(&app, &s, &code(&secret, 1), current).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        enrolment::Entity::find().one(&app.db).await.unwrap().unwrap().secret.as_base32(),
        secret,
        "the active secret is untouched"
    );

    let trail = names(&app, "admin").await;
    let trail: Vec<_> = trail.iter().filter(|e| e.starts_with("totp")).collect();
    assert_eq!(
        trail,
        ["totp_enrolment_started", "totp_enrolment_started", "totp_failed", "totp_failed", "totp_enabled"]
    );
}

#[tokio::test]
async fn an_enrolment_expires_and_two_confirmations_have_one_winner() {
    let app = TestApp::with_config(roomy()).await;
    let s = app.login().await;
    let started = app.post(TOTP, json!({"current_password": PASSWORD}), Some(&s)).await;
    let secret = started.body["secret"].as_str().unwrap().to_owned();
    enrolment::Entity::update_many()
        .col_expr(enrolment::Column::CreatedAt, Expr::value(auth::now() - totp::ENROLMENT_TTL_SECS))
        .exec(&app.db)
        .await
        .unwrap();
    let late = app.write_fresh(Method::PUT, TOTP, Some(json!({"code": code(&secret, 0)})), &s).await;
    assert_eq!(late.status, StatusCode::BAD_REQUEST, "{:?}", late.body);

    let started = app.post(TOTP, json!({"current_password": PASSWORD}), Some(&s)).await;
    let secret = started.body["secret"].as_str().unwrap();
    let tag = started.headers[header::ETAG].to_str().unwrap();
    let (now, next) = (code(secret, 0), code(secret, 1));
    let (a, b) = tokio::join!(confirm(&app, &s, &now, tag), confirm(&app, &s, &next, tag));
    let won = [&a, &b].iter().filter(|r| r.status == StatusCode::OK).count();
    assert_eq!(won, 1, "{} {}", a.status, b.status);
    assert_eq!(recovery_code::Entity::find().all(&app.db).await.unwrap().len(), 10, "one set of codes");
}

/// Logins with the password alone that overlap with enabling the second factor leave no session behind, whichever
/// comes first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn enabling_ends_logins_that_run_at_the_same_time() {
    for round in 0..5 {
        let app = TestApp::with_config(roomy()).await;
        let s = app.login().await;
        let started = app.post(TOTP, json!({"current_password": PASSWORD}), Some(&s)).await;
        let secret = started.body["secret"].as_str().unwrap().to_owned();
        let tag = started.headers[header::ETAG].to_str().unwrap().to_owned();

        let mut logins = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let router = app.router.clone();
            logins.spawn(async move {
                let body = json!({"username": "admin", "password": PASSWORD});
                post_json(&router, "/admin/api/login", body, "10.0.0.1:1").await.status
            });
        }
        // Argon2 takes a while: start in different phases of the logins.
        tokio::time::sleep(std::time::Duration::from_millis(20 * round)).await;
        assert_eq!(confirm(&app, &s, &code(&secret, 0), &tag).await.status, StatusCode::OK);
        for status in logins.join_all().await {
            assert!(matches!(status, StatusCode::OK | StatusCode::ACCEPTED), "{status}");
        }
        let left = auth::session::Entity::find().all(&app.db).await.unwrap();
        assert_eq!(left.len(), 1, "round {round}: only the session that enabled it remains");
    }
}

#[tokio::test]
async fn the_settings_are_for_signed_in_staff_and_need_csrf() {
    let app = TestApp::with_config(roomy()).await;
    let outsider = app.nonstaff_session("outsider").await;
    let staff = app.restricted_session("carol").await;
    let start = json!({"current_password": PASSWORD});
    for method in [Method::GET, Method::POST, Method::PUT, Method::DELETE] {
        let body = (method != Method::GET).then(|| start.clone());
        let anonymous = app.send(method.clone(), TOTP, body.clone(), None, &[]).await;
        assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED, "{method}");
        let nonstaff = app.send(method.clone(), TOTP, body.clone(), Some(&outsider), &[]).await;
        assert_eq!(nonstaff.status, StatusCode::FORBIDDEN, "{method}");
        if method != Method::GET {
            let no_csrf = app.send_cookie_only(method.clone(), TOTP, body.clone(), &staff.cookie, &[]).await;
            assert_eq!(no_csrf.status, StatusCode::FORBIDDEN, "{method}");
            let foreign = [("origin", "https://evil.example")];
            let cross = app.send(method.clone(), TOTP, body, Some(&staff), &foreign).await;
            assert_eq!(cross.status, StatusCode::FORBIDDEN, "{method}");
        }
    }
    assert!(enrolment::Entity::find().one(&app.db).await.unwrap().is_none());

    // No grant is needed: it is the account's own setting, and nobody else's.
    enable(&app, &staff).await;
    let admin = app.login().await;
    assert_eq!(app.get(TOTP, Some(&admin)).await.body["enabled"], false);
}

#[tokio::test]
async fn a_failed_audit_entry_leaves_nothing_enabled_and_no_code_used() {
    let app = TestApp::with_config(roomy()).await;
    let s = app.login().await;
    let started = app.post(TOTP, json!({"current_password": PASSWORD}), Some(&s)).await;
    let secret = started.body["secret"].as_str().unwrap();
    let tag = started.headers[header::ETAG].to_str().unwrap();

    app.db.execute_unprepared("ALTER TABLE admin_audit_log RENAME TO moved").await.unwrap();
    let failed = confirm(&app, &s, &code(secret, 0), tag).await;
    assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!failed.body.to_string().contains("moved"), "no internals: {:?}", failed.body);
    app.db.execute_unprepared("ALTER TABLE moved RENAME TO admin_audit_log").await.unwrap();

    assert_eq!(app.get(TOTP, Some(&s)).await.body["enabled"], false);
    assert_eq!(confirm(&app, &s, &code(secret, 0), tag).await.status, StatusCode::OK);
}

// ----- login ----------------------------------------------------------------

#[tokio::test]
async fn login_takes_two_steps_only_for_enrolled_accounts() {
    let app = TestApp::with_config(roomy()).await;
    app.restricted_session("carol").await;
    let e = enable(&app, &app.login().await).await;
    app.post("/admin/api/logout", json!({}), Some(&e.session)).await;

    // An account without a second factor: exactly the answer it always got.
    let plain = app.login_as("carol", PASSWORD, "10.0.0.1:1").await;
    assert_eq!(plain.status, StatusCode::OK);
    assert_eq!(keys(&plain.body), HashSet::from(["csrf_token", "user"]));
    assert!(plain.headers.contains_key(header::SET_COOKIE));

    // Before the password is right, an enrolled account looks like any other.
    let wrong = app.login_as("admin", "wrong password!!", "10.0.0.1:1").await;
    let unknown = app.login_as("nobody", "wrong password!!", "10.0.0.1:1").await;
    assert_eq!((wrong.status, &wrong.body), (unknown.status, &unknown.body));

    let first = app.login_as("admin", PASSWORD, "10.0.0.1:1").await;
    assert_eq!(first.status, StatusCode::ACCEPTED);
    assert!(!first.headers.contains_key(header::SET_COOKIE), "no session yet");
    assert_eq!(keys(&first.body), HashSet::from(["challenge", "expires_in", "totp_required"]));
    assert_eq!(first.body["expires_in"], 300);
    let challenge = first.body["challenge"].as_str().unwrap();
    let row = challenge::Entity::find().one(&app.db).await.unwrap().unwrap();
    assert_eq!(row.token_hash, auth::hash_token(challenge), "only the hash is stored");
    assert_eq!(row.expires_at - row.created_at, totp::CHALLENGE_TTL_SECS);

    // A wrong code does not use the challenge up; a right one signs in like any login.
    assert_eq!(with_code(&app, challenge, &wrong_code(&e.secret)).await.status, StatusCode::FORBIDDEN);
    let second = with_code(&app, challenge, &code(&e.secret, 1)).await;
    assert_eq!(second.status, StatusCode::OK, "{:?}", second.body);
    assert_eq!(second.body["user"], json!({"username": "admin"}));
    let cookie = second.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"), "{cookie}");
    let s = session_of(&second);
    assert_eq!(app.get(ACCOUNT, Some(&s)).await.status, StatusCode::OK);
    assert_eq!(app.post("/admin/api/logout", json!({}), Some(&s)).await.status, StatusCode::NO_CONTENT);

    let trail = events(&app, "admin").await;
    assert_eq!(
        trail[trail.len() - 4..],
        [
            ("login_code_required".to_owned(), None),
            ("totp_failed".to_owned(), Some(json!({"during": "login", "factor": "totp"}))),
            ("login".to_owned(), Some(json!({"second_factor": "totp"}))),
            ("logout".to_owned(), None),
        ]
    );
}

#[tokio::test]
async fn the_state_between_the_steps_is_not_a_session() {
    let app = TestApp::with_config(roomy()).await;
    enable(&app, &app.login().await).await;
    let challenge = password_step(&app, "admin", "10.0.0.1:1").await;

    let fake = Session { cookie: format!("caravel_admin_session={challenge}"), csrf: challenge.clone() };
    let bearer = format!("Bearer {challenge}");
    for path in [ACCOUNT, TOTP, "/admin/api/session", "/admin/api/models", "/api/v1/blog/summary"] {
        assert_eq!(app.get(path, Some(&fake)).await.status, StatusCode::UNAUTHORIZED, "{path}");
        let r = app.send(Method::GET, path, None, None, &[("authorization", &bearer)]).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "bearer {path}");
    }
    let write =
        app.post("/admin/api/users", json!({"username": "x", "password": PASSWORD}), Some(&fake)).await;
    assert_eq!(write.status, StatusCode::UNAUTHORIZED);
    // Nor does it reset a password.
    let reset = json!({"token": challenge, "new_password": NEW_PASSWORD});
    assert_eq!(app.post("/admin/api/reset-password", reset, None).await.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_code_works_once() {
    let app = TestApp::with_config(roomy()).await;
    let e = enable(&app, &app.login().await).await;

    // The code that confirmed the enrolment counts as used.
    let c = password_step(&app, "admin", "10.0.0.1:1").await;
    assert_eq!(with_code(&app, &c, &e.used).await.status, StatusCode::FORBIDDEN);

    time_passes(&app).await;
    let used = code(&e.secret, 0);
    assert_eq!(with_code(&app, &c, &used).await.status, StatusCode::OK);
    let c = password_step(&app, "admin", "10.0.0.1:1").await;
    assert_eq!(with_code(&app, &c, &used).await.status, StatusCode::FORBIDDEN, "replay");
    assert_eq!(
        with_code(&app, &c, &code(&e.secret, -1)).await.status,
        StatusCode::FORBIDDEN,
        "a code older than the last accepted one"
    );
    assert_eq!(with_code(&app, &c, &code(&e.secret, 1)).await.status, StatusCode::OK, "the next code");
}

/// Two instances: separate routers, connection pools and in-memory limiters on one database.
async fn second_instance(app: &TestApp) -> Router {
    let db = caravel_orm::connect(&app.t.url).await.unwrap();
    blog::router(db, roomy(), &Default::default(), None)
}

#[tokio::test]
async fn concurrent_replays_have_one_winner_across_instances() {
    let app = TestApp::with_config(roomy()).await;
    let e = enable(&app, &app.login().await).await;
    let other = second_instance(&app).await;

    // Eight logins that all passed the password step present the same code at once.
    for round in 0..3 {
        time_passes(&app).await;
        let mut requests = tokio::task::JoinSet::new();
        let now = code(&e.secret, 0);
        for i in 0..8 {
            let challenge = password_step(&app, "admin", "10.0.0.1:1").await;
            let router = if i % 2 == 0 { app.router.clone() } else { other.clone() };
            let body = json!({"challenge": challenge, "code": now});
            requests.spawn(async move { second_step(&router, body, "10.0.0.1:1").await.status });
        }
        let results = requests.join_all().await;
        assert_eq!(results.iter().filter(|s| **s == StatusCode::OK).count(), 1, "round {round}: {results:?}");
        assert!(
            results.iter().all(|s| [StatusCode::OK, StatusCode::FORBIDDEN].contains(s)),
            "round {round}: {results:?}"
        );
    }

    // The same for a recovery code.
    let mut requests = tokio::task::JoinSet::new();
    for i in 0..8 {
        let challenge = password_step(&app, "admin", "10.0.0.1:1").await;
        let router = if i % 2 == 0 { app.router.clone() } else { other.clone() };
        let body = json!({"challenge": challenge, "recovery_code": e.recovery[0]});
        requests.spawn(async move { second_step(&router, body, "10.0.0.1:1").await.status });
    }
    let results = requests.join_all().await;
    assert_eq!(results.iter().filter(|s| **s == StatusCode::OK).count(), 1, "{results:?}");
}

/// The interleaving that a race needs, without the luck: both sides hold the state from before either write.
#[tokio::test]
async fn the_write_decides_who_uses_a_step_not_an_earlier_read() {
    let app = TestApp::with_config(roomy()).await;
    enable(&app, &app.login().await).await;
    let other = caravel_orm::connect(&app.t.url).await.unwrap();
    let id = app.user_id("admin").await;
    let seen_by_a = totp::find_active(&app.db, id).await.unwrap().unwrap();
    let seen_by_b = totp::find_active(&other, id).await.unwrap().unwrap();
    let step = seen_by_a.last_step.unwrap() + 1;
    assert!(totp::claim_step(&app.db, &seen_by_a, step).await.unwrap());
    assert!(!totp::claim_step(&other, &seen_by_b, step).await.unwrap());
    // Nor does it work for a secret that was replaced in the meantime.
    totp::remove(&app.db, id).await.unwrap();
    assert!(!totp::claim_step(&other, &seen_by_b, step + 1).await.unwrap());
}

#[tokio::test]
async fn the_state_between_the_steps_is_used_once_across_instances() {
    let app = TestApp::with_config(roomy()).await;
    let e = enable(&app, &app.login().await).await;
    let other = second_instance(&app).await;
    let challenge = password_step(&app, "admin", "10.0.0.1:1").await;

    // Ten different, valid recovery codes, so that nothing but the challenge can decide.
    let mut requests = tokio::task::JoinSet::new();
    for (i, recovery) in e.recovery.iter().enumerate() {
        let router = if i % 2 == 0 { app.router.clone() } else { other.clone() };
        let body = json!({"challenge": challenge, "recovery_code": recovery});
        requests.spawn(async move { second_step(&router, body, "10.0.0.1:1").await.status });
    }
    let results = requests.join_all().await;
    assert_eq!(results.iter().filter(|s| **s == StatusCode::OK).count(), 1, "{results:?}");
    assert_eq!(results.iter().filter(|s| **s == StatusCode::UNAUTHORIZED).count(), 9, "{results:?}");
    let left = app.get(TOTP, Some(&e.session)).await.body["recovery_codes_remaining"].clone();
    assert_eq!(left, 9, "a refused request uses no recovery code up");
}

#[tokio::test]
async fn recovery_codes_work_once_for_their_owner_only() {
    let app = TestApp::with_config(roomy()).await;
    let carol = enable(&app, &app.restricted_session("carol").await).await;
    let e = enable(&app, &app.login().await).await;
    let c = password_step(&app, "admin", "10.0.0.1:1").await;
    let recover = |challenge: String, recovery: String| {
        let body = json!({"challenge": challenge, "recovery_code": recovery});
        let router = app.router.clone();
        async move { second_step(&router, body, "10.0.0.1:1").await }
    };

    assert_eq!(recover(c.clone(), carol.recovery[0].clone()).await.status, StatusCode::FORBIDDEN);
    // Typed by hand: lower case, spaces instead of hyphens.
    let typed = format!(" {} ", e.recovery[3].to_lowercase().replace('-', " "));
    let r = recover(c, typed).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    let c = password_step(&app, "admin", "10.0.0.1:1").await;
    assert_eq!(recover(c.clone(), e.recovery[3].clone()).await.status, StatusCode::FORBIDDEN, "used");
    // A recovery code is not a TOTP code, and the other way round.
    assert_eq!(with_code(&app, &c, &e.recovery[4]).await.status, StatusCode::FORBIDDEN);
    assert_eq!(recover(c.clone(), code(&e.secret, 1)).await.status, StatusCode::FORBIDDEN);
    assert_eq!(recover(c, e.recovery[4].clone()).await.status, StatusCode::OK);

    let trail = events(&app, "admin").await;
    let used: Vec<_> =
        trail.iter().filter(|(e, _)| e == "recovery_code_used").map(|(_, d)| d.clone()).collect();
    assert_eq!(used, [Some(json!({"remaining": 9})), Some(json!({"remaining": 8}))]);
    assert!(trail.contains(&("login".into(), Some(json!({"second_factor": "recovery_code"})))));
    assert_eq!(app.get(TOTP, Some(&carol.session)).await.body["recovery_codes_remaining"], 10);
}

#[tokio::test]
async fn an_expired_foreign_or_reused_state_is_refused() {
    let app = TestApp::with_config(roomy()).await;
    let carol = enable(&app, &app.restricted_session("carol").await).await;
    let e = enable(&app, &app.login().await).await;

    let c = password_step(&app, "admin", "10.0.0.1:1").await;
    // Carol's code does not finish the admin's login, nor the admin's code hers.
    assert_eq!(with_code(&app, &c, &code(&carol.secret, 1)).await.status, StatusCode::FORBIDDEN);
    let hers = password_step(&app, "carol", "10.0.0.1:1").await;
    assert_eq!(with_code(&app, &hers, &code(&e.secret, 1)).await.status, StatusCode::FORBIDDEN);

    assert_eq!(with_code(&app, &c, &code(&e.secret, 1)).await.status, StatusCode::OK);
    time_passes(&app).await;
    let next = code(&e.secret, 0);
    assert_eq!(with_code(&app, &c, &next).await.status, StatusCode::UNAUTHORIZED, "reused");

    let c = password_step(&app, "admin", "10.0.0.1:1").await;
    challenge::Entity::update_many()
        .col_expr(challenge::Column::ExpiresAt, Expr::value(auth::now()))
        .exec(&app.db)
        .await
        .unwrap();
    assert_eq!(with_code(&app, &c, &next).await.status, StatusCode::UNAUTHORIZED, "expired");
    for made_up in ["", "cl_", "cl_nonsense", &"x".repeat(100_000), &e.session.cookie] {
        assert_eq!(with_code(&app, made_up, &next).await.status, StatusCode::UNAUTHORIZED);
    }
    // None of these used the code up.
    let c = password_step(&app, "admin", "10.0.0.1:1").await;
    assert_eq!(with_code(&app, &c, &next).await.status, StatusCode::OK);
    let rows = challenge::Entity::find().all(&app.db).await.unwrap();
    assert!(rows.iter().all(|r| r.expires_at > auth::now()), "expired states are cleaned up");
}

#[tokio::test]
async fn changes_to_the_account_end_the_state_between_the_steps() {
    let app = TestApp::with_config(roomy()).await;
    let admin = app.login().await;
    let carol = enable(&app, &app.restricted_session("carol").await).await;
    let id = app.user_id("carol").await;
    let user_url = format!("/admin/api/users/{id}");

    // Deactivated.
    let c = password_step(&app, "carol", "10.0.0.1:1").await;
    let off = json!({"is_active": false, "grants": []});
    assert_eq!(app.write_fresh(Method::PUT, &user_url, Some(off), &admin).await.status, StatusCode::OK);
    assert_eq!(with_code(&app, &c, &code(&carol.secret, 1)).await.status, StatusCode::UNAUTHORIZED);
    // Without the admin's help too: `is_active` is read again for the second step.
    let set_active = |active: bool| {
        auth::user::Entity::update_many()
            .filter(auth::user::Column::Id.eq(id))
            .col_expr(auth::user::Column::IsActive, Expr::value(active))
            .exec(&app.db)
    };
    set_active(true).await.unwrap();
    assert_eq!(with_code(&app, &c, &code(&carol.secret, 1)).await.status, StatusCode::UNAUTHORIZED, "ended");
    let c = password_step(&app, "carol", "10.0.0.1:1").await;
    set_active(false).await.unwrap();
    assert_eq!(with_code(&app, &c, &code(&carol.secret, 1)).await.status, StatusCode::UNAUTHORIZED);
    let on = json!({"is_active": true, "grants": []});
    assert_eq!(app.write_fresh(Method::PUT, &user_url, Some(on), &admin).await.status, StatusCode::OK);

    // The second factor reset by a superuser: there is nothing left to check a code against.
    let c = password_step(&app, "carol", "10.0.0.1:1").await;
    let tag = app.etag(&user_url, &admin).await;
    let reset = app
        .send(Method::DELETE, &format!("{user_url}/totp"), None, Some(&admin), &[("if-match", &tag)])
        .await;
    assert_eq!(reset.status, StatusCode::NO_CONTENT, "{:?}", reset.body);
    assert_eq!(with_code(&app, &c, &code(&carol.secret, 1)).await.status, StatusCode::UNAUTHORIZED);

    // A changed password.
    let carol = enable(&app, &app.session_for("carol").await).await;
    let c = password_step(&app, "carol", "10.0.0.1:1").await;
    let change = json!({"new_password": NEW_PASSWORD});
    let changed = app.write_fresh_from(&user_url, &format!("{user_url}/password"), change, &admin).await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{:?}", changed.body);
    assert_eq!(with_code(&app, &c, &code(&carol.secret, 1)).await.status, StatusCode::UNAUTHORIZED);

    // A deleted account.
    let r = app.login_as("carol", NEW_PASSWORD, "10.0.0.1:1").await;
    let c = r.body["challenge"].as_str().unwrap().to_owned();
    auth::user::Entity::delete_by_id(id).exec(&app.db).await.unwrap();
    assert_eq!(with_code(&app, &c, &code(&carol.secret, 1)).await.status, StatusCode::UNAUTHORIZED);
    // Nobody got in with a code; the other logins were made while there was no second factor.
    let trail = events(&app, "carol").await;
    assert!(trail.iter().filter(|(e, _)| e == "login").all(|(_, d)| d.is_none()), "{trail:?}");
}

#[tokio::test]
async fn malformed_second_steps_are_refused() {
    let app = TestApp::with_config(roomy()).await;
    let e = enable(&app, &app.login().await).await;
    let c = password_step(&app, "admin", "10.0.0.1:1").await;
    let good = code(&e.secret, 1);

    for body in [
        json!({"challenge": c}),
        json!({"challenge": c, "code": good, "recovery_code": e.recovery[0]}),
        json!({"challenge": c, "code": good, "remember": true}),
        json!({"challenge": c, "code": good.parse::<u32>().unwrap()}),
        json!({"challenge": c, "code": [good]}),
        json!({"code": good}),
        json!({"challenge": null, "code": good}),
        json!([]),
    ] {
        let r = second_step(&app.router, body.clone(), "10.0.0.1:1").await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{body}");
        assert!(!r.body.to_string().contains(&good), "{}", r.body);
    }
    let huge = "7".repeat(900_000);
    for bad in
        ["", " ", "12345", "1234567", "+12345", "１２３４５６", "' OR 1=1", "\0\0\0\0\0\0", huge.as_str()]
    {
        for field in ["code", "recovery_code"] {
            let r = second_step(&app.router, json!({"challenge": c, field: bad}), "10.0.0.1:1").await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{field} {:?}", bad.get(..12));
            assert_eq!(r.body["error"]["message"], "Invalid code.");
        }
    }
    let too_big = json!({"challenge": c, "code": "7".repeat(1_100_000)});
    assert_eq!(app.post(SECOND_STEP, too_big, None).await.status, StatusCode::PAYLOAD_TOO_LARGE);
    let form = app
        .send_raw(Method::POST, SECOND_STEP, "challenge=x&code=1", "application/x-www-form-urlencoded")
        .await;
    assert_eq!(form.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let body = json!({"challenge": c, "code": good});
    let foreign = [("origin", "https://evil.example")];
    let cross = app.send(Method::POST, SECOND_STEP, Some(body), None, &foreign).await;
    assert_eq!(cross.status, StatusCode::FORBIDDEN);
    assert!(cross.body["error"]["message"].as_str().unwrap().contains("Cross-origin"));

    assert_eq!(with_code(&app, &c, &good).await.status, StatusCode::OK, "the challenge survived all of it");
}

// ----- rate limits --------------------------------------------------------------

#[tokio::test]
async fn restarting_the_login_does_not_refill_the_budget_for_codes() {
    // The defaults: 5 per account, 20 per address.
    let app = TestApp::new().await;
    let carol = enable(&app, &app.restricted_session("carol").await).await;
    let e = enable(&app, &app.login().await).await;
    let wrong = wrong_code(&e.secret);

    // Every guess from another address, with two restarts.
    let mut challenge = String::new();
    for i in 0..5 {
        if i % 2 == 0 {
            challenge = password_step(&app, "admin", &format!("10.1.0.{i}:1")).await;
        }
        let body = json!({"challenge": challenge, "code": wrong});
        let r = second_step(&app.router, body, &format!("10.1.1.{i}:1")).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "guess {i}");
    }
    let fresh = password_step(&app, "admin", "10.1.0.9:1").await;
    for factor in [json!({"code": code(&e.secret, 1)}), json!({"recovery_code": e.recovery[0]})] {
        let mut body = factor;
        body["challenge"] = json!(fresh);
        let r = second_step(&app.router, body, "10.1.2.1:1").await;
        assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "even a right code: {:?}", r.body);
        assert!(r.headers.contains_key(header::RETRY_AFTER));
    }
    // The signed-in owner shares the budget: a stolen session is no way around it.
    let body = json!({"current_password": PASSWORD, "code": code(&e.secret, 1)});
    assert_eq!(disable(&app, &e.session, body).await.status, StatusCode::TOO_MANY_REQUESTS);

    // Password steps without a code count as failed logins of the account.
    for i in 0.. {
        let r = app.login_as("admin", PASSWORD, &format!("10.1.3.{i}:1")).await;
        if r.status == StatusCode::TOO_MANY_REQUESTS {
            break;
        }
        assert!(i < 5, "the password step has no limit");
    }

    // Other accounts are not affected.
    let c = password_step(&app, "carol", "10.1.0.1:1").await;
    assert_eq!(with_code(&app, &c, &code(&carol.secret, 1)).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_right_code_refills_the_budget_and_strangers_cannot_spend_it() {
    let mut config = AdminConfig::default();
    config.login_attempts_per_user = 3;
    config.login_attempts_per_ip = 4;
    let app = TestApp::with_config(config).await;
    let e = enable(&app, &app.login().await).await;
    let wrong = wrong_code(&e.secret);

    let c = password_step(&app, "admin", "10.2.0.1:1").await;
    for _ in 0..2 {
        assert_eq!(with_code(&app, &c, &wrong).await.status, StatusCode::FORBIDDEN);
    }
    assert_eq!(with_code(&app, &c, &code(&e.secret, 1)).await.status, StatusCode::OK);

    // One address gets four tries, whatever it sends...
    for _ in 0..4 {
        let body = json!({"challenge": "cl_guess", "code": wrong});
        assert_eq!(second_step(&app.router, body, "10.2.9.9:1").await.status, StatusCode::UNAUTHORIZED);
    }
    let c = password_step(&app, "admin", "10.2.0.2:1").await;
    let body = json!({"challenge": c, "code": wrong});
    let blocked = second_step(&app.router, body.clone(), "10.2.9.9:1").await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);
    // ...and without a challenge spends nothing of the account's three.
    for i in 0..3 {
        let r = second_step(&app.router, body.clone(), &format!("10.2.8.{i}:1")).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "guess {i}");
    }
    assert_eq!(second_step(&app.router, body, "10.2.8.9:1").await.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn the_budget_for_codes_is_shared_through_redis() {
    let Some(url) = std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty()) else {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_URL to run the Redis tests");
        return;
    };
    let mut config = AdminConfig::default();
    config.login_attempts_per_user = 4;
    config.redis_url = Some(url);
    config.redis_prefix = format!("caravel-test:{}", &caravel_http::random_token()[..12]);
    let app = TestApp::with_config(config.clone()).await;
    let e = enable(&app, &app.login().await).await;
    let db = caravel_orm::connect(&app.t.url).await.unwrap();
    let other = blog::router(db, config, &Default::default(), None);

    let body = json!({
        "challenge": password_step(&app, "admin", "10.3.0.1:1").await,
        "code": wrong_code(&e.secret),
    });
    for i in 0..4 {
        let router = if i % 2 == 0 { &app.router } else { &other };
        let r = second_step(router, body.clone(), "10.3.0.1:1").await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "guess {i}");
    }
    for router in [&app.router, &other] {
        let r = second_step(router, body.clone(), "10.3.0.2:1").await;
        assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    }
}

// ----- disabling and resetting ----------------------------------------------------

#[tokio::test]
async fn disabling_needs_the_password_and_a_code() {
    let app = TestApp::with_config(roomy()).await;
    let e = enable(&app, &app.login().await).await;
    let s = &e.session;
    let good = code(&e.secret, 1);

    for (body, expected) in [
        (json!({"current_password": PASSWORD}), StatusCode::BAD_REQUEST),
        (json!({"code": good}), StatusCode::BAD_REQUEST),
        (json!({"current_password": "wrong password!!", "code": good}), StatusCode::FORBIDDEN),
        (json!({"current_password": PASSWORD, "code": wrong_code(&e.secret)}), StatusCode::FORBIDDEN),
        (json!({"current_password": PASSWORD, "code": e.used}), StatusCode::FORBIDDEN),
        (
            json!({"current_password": PASSWORD, "recovery_code": "AAAA-AAAA-AAAA-AAAA"}),
            StatusCode::FORBIDDEN,
        ),
    ] {
        assert_eq!(disable(&app, s, body.clone()).await.status, expected, "{body}");
    }
    let body = json!({"current_password": PASSWORD, "code": good});
    let unconditional = app.send(Method::DELETE, TOTP, Some(body.clone()), Some(s), &[]).await;
    assert_eq!(unconditional.status, StatusCode::PRECONDITION_REQUIRED);
    let stale = [("if-match", "\"00000000000000000000000000000000\"")];
    let r = app.send(Method::DELETE, TOTP, Some(body.clone()), Some(s), &stale).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(app.get(TOTP, Some(s)).await.body["enabled"], true);

    assert_eq!(disable(&app, s, body.clone()).await.status, StatusCode::NO_CONTENT);
    assert_eq!(app.get(TOTP, Some(s)).await.body["enabled"], false, "the session goes on");
    assert!(enrolment::Entity::find().one(&app.db).await.unwrap().is_none(), "the secret is gone");
    assert!(recovery_code::Entity::find().one(&app.db).await.unwrap().is_none());
    assert_eq!(disable(&app, s, body).await.status, StatusCode::NOT_FOUND);
    assert_eq!(app.login_as("admin", PASSWORD, "10.0.0.1:1").await.status, StatusCode::OK);

    // Without the device, a recovery code does it. The old ones went with the old enrolment.
    let again = enable(&app, s).await;
    let old = json!({"current_password": PASSWORD, "recovery_code": e.recovery[0]});
    assert_eq!(disable(&app, s, old).await.status, StatusCode::FORBIDDEN);
    let new = json!({"current_password": PASSWORD, "recovery_code": again.recovery[0]});
    assert_eq!(disable(&app, s, new).await.status, StatusCode::NO_CONTENT);
    let trail = events(&app, "admin").await;
    assert!(trail.contains(&("totp_disabled".into(), Some(json!({"second_factor": "totp"})))));
    assert_eq!(
        trail[trail.len() - 2..],
        [
            ("recovery_code_used".to_owned(), Some(json!({"remaining": 9}))),
            ("totp_disabled".to_owned(), Some(json!({"second_factor": "recovery_code"}))),
        ]
    );
}

#[tokio::test]
async fn only_another_superuser_resets_a_second_factor() {
    let app = TestApp::with_config(roomy()).await;
    let carol = enable(&app, &app.restricted_session("carol").await).await;
    app.restricted_session("dave").await;
    let admin = enable(&app, &app.login().await).await;
    let user = |id: i32| format!("/admin/api/users/{id}");
    let (carol_id, dave_id, admin_id) =
        (app.user_id("carol").await, app.user_id("dave").await, app.user_id("admin").await);
    let tag = app.etag(&user(carol_id), &admin.session).await;
    let reset = |id: i32, s: Option<Session>, tag: Option<String>| {
        let app = &app;
        async move {
            let extra: Vec<_> = tag.iter().map(|t| ("if-match", t.as_str())).collect();
            app.send(Method::DELETE, &format!("{}/totp", user(id)), None, s.as_ref(), &extra).await.status
        }
    };
    let as_admin = || Some(admin.session.clone());

    assert_eq!(reset(carol_id, None, Some(tag.clone())).await, StatusCode::UNAUTHORIZED);
    // Not even one's own, through this route.
    let as_carol = Some(carol.session.clone());
    assert_eq!(reset(carol_id, as_carol.clone(), Some(tag.clone())).await, StatusCode::FORBIDDEN);
    assert_eq!(reset(9999, as_carol, Some(tag.clone())).await, StatusCode::FORBIDDEN);
    let path = format!("{}/totp", user(carol_id));
    let no_csrf =
        app.send_cookie_only(Method::DELETE, &path, None, &admin.session.cookie, &[("if-match", &tag)]).await;
    assert_eq!(no_csrf.status, StatusCode::FORBIDDEN);

    assert_eq!(reset(9999, as_admin(), Some(tag.clone())).await, StatusCode::NOT_FOUND);
    let dave_tag = app.etag(&user(dave_id), &admin.session).await;
    assert_eq!(
        reset(dave_id, as_admin(), Some(dave_tag.clone())).await,
        StatusCode::NOT_FOUND,
        "not enabled"
    );
    assert_eq!(reset(carol_id, as_admin(), None).await, StatusCode::PRECONDITION_REQUIRED);
    assert_eq!(reset(carol_id, as_admin(), Some(dave_tag)).await, StatusCode::PRECONDITION_FAILED);
    // A stolen superuser session must not get rid of that superuser's own second factor.
    let own = app.etag(&user(admin_id), &admin.session).await;
    assert_eq!(reset(admin_id, as_admin(), Some(own)).await, StatusCode::BAD_REQUEST);
    assert_eq!(enrolment::Entity::find().all(&app.db).await.unwrap().len(), 2, "nothing was removed so far");

    assert_eq!(reset(carol_id, as_admin(), Some(tag)).await, StatusCode::NO_CONTENT);
    assert_eq!(app.get(ACCOUNT, Some(&carol.session)).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.login_as("carol", PASSWORD, "10.0.0.1:1").await.status, StatusCode::OK);
    assert_eq!(app.get(TOTP, Some(&admin.session)).await.body["enabled"], true, "nobody else's");
    let trail = audit_log::Entity::find()
        .filter(audit_log::Column::Event.eq("totp_reset"))
        .all(&app.db)
        .await
        .unwrap();
    assert_eq!(trail.len(), 1);
    assert_eq!((trail[0].username.as_str(), trail[0].record_id), ("admin", Some(i64::from(carol_id))));
}

// ----- passwords and tokens --------------------------------------------------------

#[tokio::test]
async fn a_new_password_neither_removes_nor_bypasses_the_second_factor() {
    let app = TestApp::with_config(roomy()).await;
    let admin = app.login().await;
    let carol = enable(&app, &app.restricted_session("carol").await).await;
    let still_two_steps = |password: &'static str| {
        let app = &app;
        async move {
            let r = app.login_as("carol", password, "10.0.0.1:1").await;
            assert_eq!(r.status, StatusCode::ACCEPTED, "{:?}", r.body);
            assert!(!r.headers.contains_key(header::SET_COOKIE));
        }
    };

    // Changed by the owner.
    let change = json!({"current_password": PASSWORD, "new_password": NEW_PASSWORD});
    let r = app.write_fresh_from(ACCOUNT, "/admin/api/account/password", change, &carol.session).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    still_two_steps(NEW_PASSWORD).await;

    // Set by a superuser.
    let user = format!("/admin/api/users/{}", app.user_id("carol").await);
    let set = json!({"new_password": PASSWORD});
    let r = app.write_fresh_from(&user, &format!("{user}/password"), set, &admin).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    still_two_steps(PASSWORD).await;

    // A reset token: exchanging it signs nobody in.
    let issued = app.post("/admin/api/password-resets", json!({"username": "carol"}), Some(&admin)).await;
    let exchange = json!({"token": issued.body["token"], "new_password": NEW_PASSWORD});
    let r = app.post("/admin/api/reset-password", exchange, None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(!r.headers.contains_key(header::SET_COOKIE));
    still_two_steps(NEW_PASSWORD).await;
    let r = app.login_as("carol", NEW_PASSWORD, "10.0.0.1:1").await;
    let challenge = r.body["challenge"].as_str().unwrap();
    assert_eq!(with_code(&app, challenge, &code(&carol.secret, 1)).await.status, StatusCode::OK);
}

#[tokio::test]
async fn bearer_tokens_are_not_affected() {
    let app = TestApp::with_config(roomy()).await;
    let s = app.login().await;
    let body = json!({"username": "admin", "name": "script", "ttl_seconds": 3600});
    let token =
        app.post("/admin/api/tokens", body, Some(&s)).await.body["token"].as_str().unwrap().to_owned();
    enable(&app, &s).await;
    let auth = format!("Bearer {token}");
    let r = app.send(Method::GET, "/api/v1/blog/summary", None, None, &[("authorization", &auth)]).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
}
