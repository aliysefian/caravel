//! Bearer / API tokens (M4-04, ADR-0021): issuance, revocation and the hostile
//! credentials, through the real router, a real database and the admin's real
//! sessions. Runs on SQLite and PostgreSQL alike (`TestDatabase` picks by
//! `CARAVEL_TEST_DATABASE_URL`).
//!
//! The contract under test: a token is a random 256-bit secret presented as
//! `cv_<prefix>_<secret>`, stored only as its prefix and SHA-256; it acts **as
//! its owner** (grants, `is_staff`, `is_active` re-read every request), expiry
//! and revocation are effective on the very next request, issuance is audited
//! and rate-limited, and a request carrying both a cookie and an
//! `Authorization` header is rejected rather than guessed.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use caravel_admin::AdminConfig;
use caravel_admin::permissions::{self, Action};
use common::{Session, TestApp};
use sea_orm::EntityTrait;
use serde_json::{Value, json};

const TOKENS: &str = "/admin/api/tokens";
const ADMIN_POSTS: &str = "/admin/api/models/posts/records";
const POSTS: &str = "/api/v1/posts";
const NOTES: &str = "/api/v1/notes";
const SUMMARY: &str = "/api/v1/blog/summary";

/// The `Authorization` header a bearer credential is presented with.
fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

async fn issue(app: &TestApp, s: &Session, username: &str, name: &str, ttl_seconds: i64) -> Value {
    app.post(TOKENS, json!({"username": username, "name": name, "ttl_seconds": ttl_seconds}), Some(s))
        .await
        .body
}

/// Count the audit rows whose event starts with `token_`.
async fn token_event_count(app: &TestApp, s: &Session) -> usize {
    let audit = app.get("/admin/api/audit?per_page=100", Some(s)).await;
    audit.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event"].as_str().is_some_and(|ev| ev.starts_with("token_")))
        .count()
}

#[tokio::test]
async fn issuance_shows_the_secret_once_and_revocation_is_final() {
    let app = TestApp::new().await;
    let admin = app.login().await;

    // Issuance: 201, the plaintext secret exactly once, an ETag for the lifecycle.
    let created =
        app.post(TOKENS, json!({"username": "admin", "name": "ci", "ttl_seconds": 3600}), Some(&admin)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let token =
        created.body["token"].as_str().expect("the plaintext secret appears exactly once, here").to_owned();
    assert!(token.starts_with("cv_"), "the presented form is cv_<prefix>_<secret>");
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(created.body["user_id"].as_i64().unwrap(), app.user_id("admin").await as i64);
    assert_eq!(created.body["name"].as_str().unwrap(), "ci");
    assert!(created.body["expires_at"].as_i64().unwrap() > created.body["created_at"].as_i64().unwrap());
    assert!(created.body["last_used_at"].is_null());
    assert!(created.body["revoked_at"].is_null());
    assert!(created.headers.get(header::ETAG).is_some(), "the ETag drives DELETE's If-Match");

    // The listing shows the lifecycle but never the secret.
    let listed = app.get(TOKENS, Some(&admin)).await;
    assert_eq!(listed.status, StatusCode::OK);
    let results = listed.body["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["id"].as_i64().unwrap(), id);
    assert!(!listed.body.to_string().contains(&token), "the secret must not appear in the listing");

    // DELETE is gated by If-Match: 428 without, 412 when stale, 204 when current.
    let url = format!("{TOKENS}/{id}");
    assert_eq!(app.get("/admin/api/tokens/999999", Some(&admin)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&admin), &[]).await.status,
        StatusCode::PRECONDITION_REQUIRED
    );
    let etag = app.etag(&url, &admin).await;
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&admin), &[("if-match", "\"0000000000000000\"")])
            .await
            .status,
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&admin), &[("if-match", &etag)]).await.status,
        StatusCode::NO_CONTENT
    );

    // Revocation is effective on the token's very next request…
    let h = bearer(&token);
    assert_eq!(
        app.send(Method::GET, SUMMARY, None, None, &[("authorization", h.as_str())]).await.status,
        StatusCode::UNAUTHORIZED
    );

    // …and re-revoking is idempotent: the original `revoked_at` is kept and no
    // second audit row appears (a replayed, revoked token is not audited either).
    let after = app.get(&url, Some(&admin)).await;
    let revoked_at = after.body["revoked_at"].as_i64().unwrap();
    let etag2 = after.headers.get(header::ETAG).unwrap().to_str().unwrap().to_owned();
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&admin), &[("if-match", &etag2)]).await.status,
        StatusCode::NO_CONTENT
    );
    let later = app.get(&url, Some(&admin)).await;
    assert_eq!(later.body["revoked_at"].as_i64().unwrap(), revoked_at);
    let audit = app.get("/admin/api/audit?per_page=100", Some(&admin)).await;
    let events: Vec<String> = audit.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["event"].as_str())
        .map(str::to_owned)
        .collect();
    assert_eq!(events.iter().filter(|e| *e == "token_created").count(), 1);
    assert_eq!(events.iter().filter(|e| *e == "token_revoked").count(), 1, "the replay adds no audit row");
}

#[tokio::test]
async fn a_bearer_token_acts_as_its_owner() {
    let app = TestApp::new().await;
    let admin = app.login().await;

    // A draft post exists; only the `view` grant (or a superuser) reveals it.
    let draft = app
        .post(ADMIN_POSTS, json!({"title": "draft", "content": "c", "published": false}), Some(&admin))
        .await;
    assert_eq!(draft.status, StatusCode::CREATED, "{:?}", draft.body);

    let created = app
        .post(TOKENS, json!({"username": "admin", "name": "admin-token", "ttl_seconds": 3600}), Some(&admin))
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let token = created.body["token"].as_str().unwrap().to_owned();
    let h = bearer(&token);

    // Anonymous sees only published posts; the admin's token sees the draft too…
    assert_eq!(app.get(POSTS, None).await.body["count"], 0);
    let with_token = app.send(Method::GET, POSTS, None, None, &[("authorization", h.as_str())]).await;
    assert_eq!(with_token.status, StatusCode::OK);
    assert_eq!(with_token.body["count"], 1);

    // …and writes without a cookie or a CSRF header: a bearer request carries no
    // ambient credential, so CSRF does not apply (ADR-0021).
    let made = app
        .send(
            Method::POST,
            POSTS,
            Some(json!({"title": "from-token", "content": "c"})),
            None,
            &[("authorization", h.as_str())],
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{:?}", made.body);

    // A restricted account's token does only what that account may do: tokens
    // never widen authority. The worker holds no post grants, so post writes stay
    // forbidden; the notes grants below are exactly what lets the row policy — not
    // a 403 — be the authority under test.
    let _worker_session = app.restricted_session("worker").await;
    let worker_id = app.user_id("worker").await;
    permissions::grant(&app.db, "worker", "notes", &[Action::View, Action::Add]).await.unwrap();
    let worker_token = app
        .post(
            TOKENS,
            json!({"username": "worker", "name": "worker-token", "ttl_seconds": 3600}),
            Some(&admin),
        )
        .await;
    assert_eq!(worker_token.status, StatusCode::CREATED, "{:?}", worker_token.body);
    let wt = bearer(worker_token.body["token"].as_str().unwrap());

    // No post grants: writes are forbidden and drafts stay out of scope…
    assert_eq!(
        app.send(Method::GET, POSTS, None, None, &[("authorization", wt.as_str())]).await.body["count"],
        0
    );
    assert_eq!(
        app.send(
            Method::POST,
            POSTS,
            Some(json!({"title": "x", "content": "c"})),
            None,
            &[("authorization", wt.as_str())]
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );

    // …and the owner-only note rows are scoped to the owner through a token too
    // (ADR-0020): the worker may create their own note, never the admin's, and
    // sees only their own.
    let mine = app
        .send(
            Method::POST,
            NOTES,
            Some(json!({"owner_id": worker_id, "body": "mine"})),
            None,
            &[("authorization", wt.as_str())],
        )
        .await;
    assert_eq!(mine.status, StatusCode::CREATED, "{:?}", mine.body);
    let theirs = app
        .send(
            Method::POST,
            NOTES,
            Some(json!({"owner_id": app.user_id("admin").await, "body": "not mine"})),
            None,
            &[("authorization", wt.as_str())],
        )
        .await;
    assert_eq!(theirs.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", theirs.body);
    assert_eq!(
        app.send(Method::GET, NOTES, None, None, &[("authorization", wt.as_str())]).await.body["count"],
        1
    );

    // `last_used_at` is set on first use and not rewritten within the throttle
    // window (the session glue uses the same rule).
    let last_used = || async {
        let listed = app.get(TOKENS, Some(&admin)).await;
        listed.body["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"].as_str() == Some("admin-token"))
            .unwrap()["last_used_at"]
            .as_i64()
            .unwrap()
    };
    let first = last_used().await;
    assert!(first > 0);
    app.send(Method::GET, POSTS, None, None, &[("authorization", h.as_str())]).await;
    assert_eq!(last_used().await, first, "a second use within the window does not rewrite it");
}

#[tokio::test]
async fn issuance_validates_its_input() {
    let app = TestApp::new().await;
    let admin = app.login().await;

    // Server-side validation is the authority: an inactive or unknown owner, a
    // blank or overlong name, an out-of-range TTL and unknown fields are all 400.
    let bad: Vec<Value> = vec![
        json!({"username": "ghost", "name": "x", "ttl_seconds": 60}),
        json!({"username": "admin", "name": "", "ttl_seconds": 60}),
        json!({"username": "admin", "name": "x".repeat(101), "ttl_seconds": 60}),
        json!({"username": "admin", "name": "x", "ttl_seconds": 0}),
        json!({"username": "admin", "name": "x", "ttl_seconds": -5}),
        json!({"username": "admin", "name": "x", "ttl_seconds": 315_360_001}),
        json!({"username": "admin", "name": "x", "ttl_seconds": 60, "extra": 1}),
    ];
    for body in bad {
        assert_eq!(
            app.post(TOKENS, body.clone(), Some(&admin)).await.status,
            StatusCode::BAD_REQUEST,
            "{body}"
        );
    }
    // The boundaries are accepted: a 100-character name, a ten-year TTL.
    assert_eq!(
        app.post(
            TOKENS,
            json!({"username": "admin", "name": "x".repeat(100), "ttl_seconds": 315_360_000}),
            Some(&admin)
        )
        .await
        .status,
        StatusCode::CREATED
    );
}

#[tokio::test]
async fn hostile_credentials_are_rejected_and_not_audited() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let created =
        app.post(TOKENS, json!({"username": "admin", "name": "t", "ttl_seconds": 3600}), Some(&admin)).await;
    let token = created.body["token"].as_str().unwrap().to_owned();
    let before = token_event_count(&app, &admin).await;

    // Truncated secret, right prefix with the wrong secret, wrong shape, the
    // presented form without its scheme: all 401, none audited (failed lookups
    // are rate-limited, not audited).
    let truncated = token[..token.len() - 5].to_owned();
    let wrong_secret = format!("cv_{}__{}", &token[3..11], "x".repeat(42));
    for credential in [truncated, wrong_secret, "garbage".to_owned(), "cv_".to_owned()] {
        assert_eq!(
            app.send(Method::GET, SUMMARY, None, None, &[("authorization", credential.as_str())])
                .await
                .status,
            StatusCode::UNAUTHORIZED,
            "credential {credential:?} must be rejected"
        );
    }
    assert_eq!(token_event_count(&app, &admin).await, before, "failed lookups add no audit rows");
}

#[tokio::test]
async fn expired_tokens_are_rejected_and_audited() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let created =
        app.post(TOKENS, json!({"username": "admin", "name": "brief", "ttl_seconds": 1}), Some(&admin)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let token = created.body["token"].as_str().unwrap().to_owned();
    let h = bearer(&token);

    // Past the expiry the token is rejected — deterministically: `expires_at` is
    // a whole-second timestamp, so 1.1 s after issuance it has passed.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(
        app.send(Method::GET, SUMMARY, None, None, &[("authorization", h.as_str())]).await.status,
        StatusCode::UNAUTHORIZED
    );
    // Use after expiry is audited (use after revocation is not).
    let audit = app.get("/admin/api/audit?per_page=100", Some(&admin)).await;
    assert!(audit.body["results"].as_array().unwrap().iter().any(|e| e["event"] == "token_expired_use"));
    // …and the rejection is stable.
    assert_eq!(
        app.send(Method::GET, SUMMARY, None, None, &[("authorization", h.as_str())]).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn deactivating_the_owner_stops_their_tokens() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let _worker_session = app.restricted_session("worker").await;
    let worker_id = app.user_id("worker").await;

    let created =
        app.post(TOKENS, json!({"username": "worker", "name": "w", "ttl_seconds": 3600}), Some(&admin)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let h = bearer(created.body["token"].as_str().unwrap());

    // It works while the owner is active…
    assert_eq!(
        app.send(Method::GET, SUMMARY, None, None, &[("authorization", h.as_str())]).await.status,
        StatusCode::OK
    );

    // …deactivating the owner through the admin API…
    let url = format!("/admin/api/users/{worker_id}");
    let etag = app.etag(&url, &admin).await;
    let deactivated = app
        .send(
            Method::PUT,
            &url,
            Some(json!({"is_active": false, "grants": []})),
            Some(&admin),
            &[("if-match", &etag)],
        )
        .await;
    assert_eq!(deactivated.status, StatusCode::OK, "{:?}", deactivated.body);

    // …stops every token on its very next request: the owner is re-read per request.
    assert_eq!(
        app.send(Method::GET, SUMMARY, None, None, &[("authorization", h.as_str())]).await.status,
        StatusCode::UNAUTHORIZED
    );
    // Issuance for a deactivated account is refused.
    assert_eq!(
        app.post(TOKENS, json!({"username": "worker", "name": "w2", "ttl_seconds": 60}), Some(&admin))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn presenting_both_credentials_is_rejected() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let created =
        app.post(TOKENS, json!({"username": "admin", "name": "t", "ttl_seconds": 3600}), Some(&admin)).await;
    let token = created.body["token"].as_str().unwrap().to_owned();

    // A request carrying both a session cookie and an Authorization header is
    // rejected rather than guessed — whatever the header says (ADR-0021).
    for value in [bearer(&token), "Basic dXNlcjpwYXNz".to_owned(), "garbage".to_owned()] {
        assert_eq!(
            app.send(Method::GET, SUMMARY, None, Some(&admin), &[("authorization", value.as_str())])
                .await
                .status,
            StatusCode::BAD_REQUEST,
            "header {value:?} must not be guessable"
        );
    }
    // Unsafe methods too: the 400 comes before any CSRF consideration.
    assert_eq!(
        app.send(
            Method::POST,
            POSTS,
            Some(json!({"title": "x", "content": "c"})),
            Some(&admin),
            &[("authorization", bearer(&token).as_str())]
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    // Either credential alone still works.
    assert_eq!(app.send(Method::GET, SUMMARY, None, Some(&admin), &[]).await.status, StatusCode::OK);
    assert_eq!(
        app.send(Method::GET, SUMMARY, None, None, &[("authorization", bearer(&token).as_str())])
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn the_admin_surface_ignores_bearer_headers() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let created =
        app.post(TOKENS, json!({"username": "admin", "name": "t", "ttl_seconds": 3600}), Some(&admin)).await;
    let h = bearer(created.body["token"].as_str().unwrap());

    // The admin surface authenticates sessions only: a bearer header is ignored,
    // so an unsessioned request is anonymous (401), not authenticated.
    for path in ["/admin/api/models", TOKENS, "/admin/api/audit"] {
        assert_eq!(
            app.send(Method::GET, path, None, None, &[("authorization", h.as_str())]).await.status,
            StatusCode::UNAUTHORIZED,
            "GET {path}"
        );
    }
    // With a session the routes answer as usual — the session is the authority.
    assert_eq!(app.get(TOKENS, Some(&admin)).await.status, StatusCode::OK);
}

#[tokio::test]
async fn non_superusers_cannot_manage_tokens() {
    let app = TestApp::new().await;
    let staffer = app.restricted_session("staffer").await;
    let outsider = app.nonstaff_session("outsider").await;

    for s in [&staffer, &outsider] {
        assert_eq!(app.get(TOKENS, Some(s)).await.status, StatusCode::FORBIDDEN);
        assert_eq!(
            app.post(TOKENS, json!({"username": "admin", "name": "x", "ttl_seconds": 60}), Some(s))
                .await
                .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            app.send(Method::DELETE, "/admin/api/tokens/1", None, Some(s), &[("if-match", "\"00000000\"")])
                .await
                .status,
            StatusCode::FORBIDDEN
        );
    }
}

#[tokio::test]
async fn issuance_and_failed_lookups_are_rate_limited() {
    // `AdminConfig` is `#[non_exhaustive]`: build it from `Default` and set the fields.
    let mut config = AdminConfig::default();
    config.login_attempts_per_ip = 3;
    let app = TestApp::with_config(config).await;
    let admin = app.login().await;
    let ip_a = "10.9.8.7:4321";
    let ip_b = "10.9.8.8:4321";
    let ip_c = "10.9.8.9:4321";

    // Issuance: the budget is per client address.
    for i in 0..3 {
        let r = app
            .send(
                Method::POST,
                TOKENS,
                Some(json!({"username": "admin", "name": format!("t{i}"), "ttl_seconds": 3600})),
                Some(&admin),
                &[("x-test-ip", ip_a)],
            )
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    }
    let blocked = app
        .send(
            Method::POST,
            TOKENS,
            Some(json!({"username": "admin", "name": "t3", "ttl_seconds": 3600})),
            Some(&admin),
            &[("x-test-ip", ip_a)],
        )
        .await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(blocked.headers.get(header::RETRY_AFTER).is_some());
    // A different client address has its own budget…
    assert_eq!(
        app.send(
            Method::POST,
            TOKENS,
            Some(json!({"username": "admin", "name": "t", "ttl_seconds": 3600})),
            Some(&admin),
            &[("x-test-ip", ip_b)]
        )
        .await
        .status,
        StatusCode::CREATED
    );

    // …and failed bearer lookups are rate-limited per client address too: once
    // the budget is spent, even a valid credential is refused until it slides
    // (the login limiter's precedent — fail closed).
    let bogus = bearer(&format!("cv_{}__{}", "x".repeat(8), "x".repeat(43)));
    for _ in 0..3 {
        assert_eq!(
            app.send(
                Method::GET,
                SUMMARY,
                None,
                None,
                &[("authorization", bogus.as_str()), ("x-test-ip", ip_c)]
            )
            .await
            .status,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        app.send(Method::GET, SUMMARY, None, None, &[("authorization", bogus.as_str()), ("x-test-ip", ip_c)])
            .await
            .status,
        StatusCode::TOO_MANY_REQUESTS
    );
    let good = app
        .send(
            Method::GET,
            SUMMARY,
            None,
            None,
            &[
                (
                    "authorization",
                    bearer(issue(&app, &admin, "admin", "t", 3600).await["token"].as_str().unwrap()).as_str(),
                ),
                ("x-test-ip", ip_c),
            ],
        )
        .await;
    assert_eq!(
        good.status,
        StatusCode::TOO_MANY_REQUESTS,
        "a spent budget refuses everyone from that address"
    );
}

#[tokio::test]
async fn the_secret_is_never_stored() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let created =
        app.post(TOKENS, json!({"username": "admin", "name": "t", "ttl_seconds": 3600}), Some(&admin)).await;
    let token = created.body["token"].as_str().unwrap().to_owned();
    let id = created.body["id"].as_i64().unwrap() as i32;

    // The presented form is `cv_` + 8-char prefix + `_` + 43-char secret; the
    // database holds the prefix and the SHA-256 of the secret — never the secret.
    let row = caravel_admin::tokens::Entity::find_by_id(id).one(&app.db).await.unwrap().unwrap();
    assert_eq!(&token[3..11], row.prefix);
    assert_eq!(row.token_hash, caravel_admin::auth::hash_token(&token[12..]));
    assert!(!row.token_hash.contains(&token[12..]));

    // Two tokens for the same user never collide: each secret is independent.
    let second =
        app.post(TOKENS, json!({"username": "admin", "name": "t2", "ttl_seconds": 3600}), Some(&admin)).await;
    assert_ne!(second.body["token"].as_str().unwrap(), token.as_str());

    // The listing and the row view carry the lifecycle only.
    let listed = app.get(TOKENS, Some(&admin)).await;
    assert!(!listed.body.to_string().contains(&token[12..]), "the secret leaked into the listing");
    let single = app.get(&format!("{TOKENS}/{id}"), Some(&admin)).await;
    assert!(!single.body.to_string().contains(&token[12..]), "the secret leaked into the row view");
}

/// The REST document offers bearer tokens on every operation, and every one of them really takes one: with no
/// CSRF token, and with no operation falling back to 401/403 for the token of a superuser.
#[tokio::test]
async fn every_documented_operation_accepts_the_documented_bearer_scheme() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let token = issue(&app, &admin, "admin", "doc", 600).await["token"].as_str().unwrap().to_owned();
    let auth = bearer(&token);
    let doc = app.send(Method::GET, "/openapi.json", None, None, &[("authorization", &auth)]).await.body;
    assert_eq!(doc["components"]["securitySchemes"]["bearerToken"]["scheme"], "bearer");

    let mut checked = 0;
    for (path, item) in doc["paths"].as_object().unwrap() {
        for method in ["get", "post", "put", "patch", "delete"] {
            let Some(op) = item.get(method) else { continue };
            let at = format!("{method} {path}");
            assert!(op["security"].as_array().unwrap().contains(&json!({ "bearerToken": [] })), "{at}");
            let m: Method = method.to_uppercase().parse().unwrap();
            let uri = path.replace("{id}", "999999");
            let r = app.send(m, &uri, Some(json!({})), None, &[("authorization", &auth)]).await;
            assert!(
                !matches!(r.status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
                "{at}: {} {:?}",
                r.status,
                r.body
            );
            assert!(r.status.as_u16() < 500, "{at}: {}", r.status);
            checked += 1;
        }
    }
    assert!(checked >= 18, "{checked}");
}
