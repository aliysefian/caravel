//! Session self-service (M4-08): an administrator lists and revokes **own**
//! sessions through the real router, a real database and the admin's real
//! sessions. Runs on SQLite and PostgreSQL alike (`TestDatabase` picks by
//! `CARAVEL_TEST_DATABASE_URL`).
//!
//! The contract under test: the list shows only the caller's own sessions (one
//! of them flagged `current`), a revoked session is a 401 on its very next
//! request (the M4-08 done-when), revoking your current session signs you out,
//! another user's session id is a 404 (existence is not revealed), and every
//! write is gated by `If-Match` and audited.

mod common;

use axum::http::{Method, StatusCode};
use common::{Session, TestApp};

const SESSIONS: &str = "/admin/api/sessions";

/// The ids of the caller's sessions, oldest first.
async fn own_ids(app: &TestApp, s: &Session) -> Vec<i64> {
    let r = app.get(SESSIONS, Some(s)).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    let results = r.body["results"].as_array().unwrap();
    results.iter().map(|row| row["id"].as_i64().unwrap()).collect()
}

#[tokio::test]
async fn own_sessions_are_listed_and_revocation_is_final() {
    let app = TestApp::new().await;
    let first = app.login().await;
    // A second sign-in of the same account: a second session row, same owner.
    let second = app.session_for("admin").await;
    assert_ne!(first.cookie, second.cookie);

    // Anonymous: 401, and the route exists at all only behind a session.
    assert_eq!(app.get(SESSIONS, None).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        app.send(Method::DELETE, &format!("{SESSIONS}/1"), None, None, &[]).await.status,
        StatusCode::UNAUTHORIZED
    );
    // Non-staff accounts cannot reach any `/admin/` route (ADR-0021).
    let nonstaff = app.nonstaff_session("outsider").await;
    assert_eq!(app.get(SESSIONS, Some(&nonstaff)).await.status, StatusCode::FORBIDDEN);

    // The list shows both of the caller's sessions, oldest first, and flags
    // exactly one as current — the one the request authenticated with.
    let ids = own_ids(&app, &first).await;
    assert_eq!(ids.len(), 2, "both sign-ins are rows of the same account");
    assert!(ids[0] < ids[1], "the list is oldest first");
    let listed = app.get(SESSIONS, Some(&first)).await;
    let results = listed.body["results"].as_array().unwrap();
    let currents: Vec<&serde_json::Value> = results.iter().filter(|r| r["current"] == true).collect();
    assert_eq!(currents.len(), 1, "exactly one row is the caller's own current session");
    // The view carries the lifecycle only: no secret, no CSRF token.
    let mut keys: Vec<&str> = results[0].as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(keys, vec!["created_at", "current", "expires_at", "id", "last_seen_at"]);
    assert!(results[0]["expires_at"].as_i64().unwrap() > results[0]["created_at"].as_i64().unwrap());

    // An unknown id is a 404 — with or without a valid `If-Match`.
    assert_eq!(app.get(&format!("{SESSIONS}/999999"), Some(&first)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        app.send(
            Method::DELETE,
            &format!("{SESSIONS}/999999"),
            None,
            Some(&first),
            &[("if-match", "\"0000000000000000\"")]
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );

    // DELETE is gated by If-Match: 428 without, 403 without the CSRF header,
    // 412 when stale, 204 when current.
    let url = format!("{SESSIONS}/{}", ids[1]);
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&first), &[]).await.status,
        StatusCode::PRECONDITION_REQUIRED
    );
    let etag = app.etag(&url, &first).await;
    assert_eq!(
        app.send_cookie_only(Method::DELETE, &url, None, &first.cookie, &[("if-match", &etag)]).await.status,
        StatusCode::FORBIDDEN,
        "a write without the CSRF header is refused"
    );
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&first), &[("if-match", "\"0000000000000000\"")])
            .await
            .status,
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&first), &[("if-match", &etag)]).await.status,
        StatusCode::NO_CONTENT
    );

    // The M4-08 done-when: the revoked session is a 401 on its very next
    // request, while the caller's own session is unaffected.
    assert_eq!(app.get("/admin/api/session", Some(&second)).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.get("/admin/api/session", Some(&first)).await.status, StatusCode::OK);
    assert_eq!(own_ids(&app, &first).await, vec![ids[0]], "the revoked row is gone");
    // A replayed DELETE is a 404: the row is destroyed, not marked.
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&first), &[("if-match", &etag)]).await.status,
        StatusCode::NOT_FOUND
    );

    // The revocation is audited, with the row's lifecycle in `before`.
    let audit = app.get("/admin/api/audit?per_page=100", Some(&first)).await;
    let revoked: Vec<&serde_json::Value> = audit.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event"] == "session_revoked")
        .collect();
    assert_eq!(revoked.len(), 1);
    assert_eq!(revoked[0]["detail"]["session"]["id"], ids[1]);
    assert_eq!(revoked[0]["detail"]["before"]["id"], ids[1]);
}

#[tokio::test]
async fn revoking_your_current_session_signs_you_out() {
    let app = TestApp::new().await;
    let me = app.login().await;

    // Find the caller's current row and revoke it with its own ETag.
    let listed = app.get(SESSIONS, Some(&me)).await;
    let current = listed.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["current"] == true)
        .expect("the caller's session is listed as current")
        .clone();
    let url = format!("{SESSIONS}/{}", current["id"]);
    let etag = app.etag(&url, &me).await;
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&me), &[("if-match", &etag)]).await.status,
        StatusCode::NO_CONTENT
    );

    // The next request with that cookie is a 401 — the account itself still works.
    assert_eq!(app.get("/admin/api/session", Some(&me)).await.status, StatusCode::UNAUTHORIZED);
    let relogged = app.login().await;
    assert_eq!(app.get("/admin/api/session", Some(&relogged)).await.status, StatusCode::OK);
    assert_eq!(own_ids(&app, &relogged).await.len(), 1, "one fresh session after signing back in");
}

#[tokio::test]
async fn another_users_session_id_is_a_404() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let other = app.restricted_session("colleague").await;

    // Each account sees only its own sessions…
    let mine = own_ids(&app, &admin).await;
    let theirs = own_ids(&app, &other).await;
    assert_eq!(mine.len(), 1);
    assert_eq!(theirs.len(), 1);
    assert_ne!(mine[0], theirs[0]);

    // …and the other account's id is indistinguishable from a missing one.
    let url = format!("{SESSIONS}/{}", theirs[0]);
    assert_eq!(app.get(&url, Some(&admin)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&admin), &[("if-match", "\"0000000000000000\"")])
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    // The owner can still see and revoke it.
    assert_eq!(app.get(&url, Some(&other)).await.status, StatusCode::OK);
    let etag = app.etag(&url, &other).await;
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&other), &[("if-match", &etag)]).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(app.get("/admin/api/session", Some(&other)).await.status, StatusCode::UNAUTHORIZED);
}
