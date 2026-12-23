//! Single-use password reset tokens (M4-07): a superuser issues a short-lived
//! credential for an account and the owner redeems it exactly once. Runs on
//! SQLite and PostgreSQL alike (`TestDatabase` picks by `CARAVEL_TEST_DATABASE_URL`).
//!
//! The contract under test: issuance is superuser-only, audited and requires an
//! active owner; issuance supersedes the account's outstanding tokens; the
//! exchange is public (it *is* the credential), rate-limited, origin-checked,
//! and a rejected password does not burn the token; redemption replaces the
//! password, destroys every session of the account and is single-use — unknown,
//! expired and already-used tokens all get the same generic refusal (no oracle).

mod common;

use axum::http::{Method, StatusCode, header};
use caravel_admin::{AdminConfig, auth, resets};
use common::{PASSWORD, TestApp};
use sea_orm::{ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter};
use serde_json::{Value, json};

const ISSUE: &str = "/admin/api/password-resets";
const EXCHANGE: &str = "/admin/api/reset-password";
const ACCOUNT: &str = "/admin/api/account";

const NEW_PASSWORD: &str = "a new strong password";

/// Issue a reset token for `username` as the given session.
async fn issue(app: &TestApp, s: Option<&common::Session>, username: Value) -> common::Resp {
    app.send(Method::POST, ISSUE, Some(json!({"username": username})), s, &[]).await
}

/// Redeem a reset token. The exchange carries no ambient credential: it is
/// deliberately anonymous, like login.
async fn exchange(app: &TestApp, token: &str, new_password: &str, ip: &str) -> common::Resp {
    app.send(
        Method::POST,
        EXCHANGE,
        Some(json!({"token": token, "new_password": new_password})),
        None,
        &[("x-test-ip", ip)],
    )
    .await
}

/// The rows stored for a user, oldest first (the secret itself is never among
/// them: only hashes).
async fn reset_rows(app: &TestApp, user_id: i32) -> Vec<resets::Model> {
    resets::Entity::find().filter(resets::Column::UserId.eq(user_id)).all(&app.db).await.unwrap()
}

async fn event_count(app: &TestApp, s: &common::Session, event: &str) -> usize {
    let audit = app.get("/admin/api/audit?per_page=100", Some(s)).await;
    audit.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event"].as_str().is_some_and(|ev| ev == event))
        .count()
}

#[tokio::test]
async fn issuance_is_gated_audited_and_stores_only_the_hash() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let admin_id = app.user_id("admin").await; // "admin" is the seeded superuser

    // Anonymous: 401. Non-superuser staff: 403. Unknown or inactive owner: 400.
    assert_eq!(issue(&app, None, json!("carol")).await.status, StatusCode::UNAUTHORIZED);
    let staff = app.restricted_session("carol").await;
    assert_eq!(issue(&app, Some(&staff), json!("admin")).await.status, StatusCode::FORBIDDEN);
    assert_eq!(issue(&app, Some(&admin), json!("nobody")).await.status, StatusCode::BAD_REQUEST);
    // Unknown fields are refused, not ignored.
    let extra =
        app.send(Method::POST, ISSUE, Some(json!({"username": "carol", "ttl": 1})), Some(&admin), &[]).await;
    assert_eq!(extra.status, StatusCode::BAD_REQUEST);

    // Issuance for an active account: 201, the plaintext exactly once, in this
    // response; the database stores only its SHA-256.
    let created = issue(&app, Some(&admin), json!("admin")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let token = created.body["token"].as_str().expect("the plaintext exists exactly once, here").to_owned();
    assert!(token.starts_with("cr_"), "the presented form is cr_<secret>");
    assert_eq!(created.body["user_id"].as_i64().unwrap(), i64::from(admin_id));
    assert_eq!(created.body["username"].as_str().unwrap(), "admin");
    let ttl = created.body["expires_at"].as_i64().unwrap() - created.body["created_at"].as_i64().unwrap();
    assert_eq!(ttl, resets::RESET_TTL_SECS, "the window is server-set, not client-controlled");

    let rows = reset_rows(&app, admin_id).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].token_hash, auth::hash_token(&token), "stored form is the hash of the presented one");
    assert_eq!(rows[0].token_hash.len(), 64, "the stored form is the SHA-256 hex digest, never the secret");
    assert!(rows[0].used_at.is_none());

    // Issuance is audited under the issuing administrator.
    assert_eq!(event_count(&app, &admin, "reset_token_created").await, 1);
}

#[tokio::test]
async fn issuance_supersedes_the_accounts_outstanding_tokens() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let carol_id = {
        auth::create_user(&app.db, "carol", PASSWORD, false, true).await.unwrap();
        app.user_id("carol").await
    };

    let first = issue(&app, Some(&admin), json!("carol")).await;
    assert_eq!(first.status, StatusCode::CREATED);
    let first_token = first.body["token"].as_str().unwrap().to_owned();
    let second = issue(&app, Some(&admin), json!("carol")).await;
    assert_eq!(second.status, StatusCode::CREATED);
    let second_token = second.body["token"].as_str().unwrap().to_owned();
    assert_ne!(first_token, second_token);

    // Only the newest outstanding token survives: the old one is refused with
    // the same generic answer an unknown token gets.
    assert_eq!(reset_rows(&app, carol_id).await.len(), 1, "issuance supersedes, it does not accumulate");
    let refused = exchange(&app, &first_token, NEW_PASSWORD, "10.0.0.1:4001").await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body["error"]["message"].as_str().unwrap(), "Invalid or expired reset token.");
    // The superseded refusal did not burn the newest token either.
    assert_eq!(
        exchange(&app, &second_token, NEW_PASSWORD, "10.0.0.1:4001").await.status,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn exchange_replaces_the_password_destroys_sessions_and_is_single_use() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    // A staff account with a live session of its own, created before the reset.
    let carol = app.restricted_session("carol").await;
    let carol_id = app.user_id("carol").await;

    let created = issue(&app, Some(&admin), json!("carol")).await;
    let token = created.body["token"].as_str().unwrap().to_owned();

    // Redemption: 204, no body, no ambient credential required.
    assert_eq!(exchange(&app, &token, NEW_PASSWORD, "10.0.0.2:4001").await.status, StatusCode::NO_CONTENT);

    // Every session of the account is destroyed (the password-change precedent).
    let stale = app.get(ACCOUNT, Some(&carol)).await;
    assert_eq!(stale.status, StatusCode::UNAUTHORIZED, "the pre-reset session must be dead");
    // The old password no longer works…
    assert_eq!(app.login_as("carol", PASSWORD, "10.0.0.2:4002").await.status, StatusCode::UNAUTHORIZED);
    // …and the new one does.
    assert_eq!(app.login_as("carol", NEW_PASSWORD, "10.0.0.2:4002").await.status, StatusCode::OK);

    // Single use: the same token is refused again, with the generic answer.
    let again = exchange(&app, &token, NEW_PASSWORD, "10.0.0.2:4001").await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(again.body["error"]["message"].as_str().unwrap(), "Invalid or expired reset token.");
    // The consumed row is kept (used_at set), for the audit trail.
    let rows = reset_rows(&app, carol_id).await;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].used_at.is_some(), "consumption is recorded, not erased");

    // The redemption is audited under the account whose password changed.
    let audit = app.get("/admin/api/audit?per_page=100", Some(&admin)).await;
    let entry = audit.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"].as_str().is_some_and(|ev| ev == "password_reset"))
        .expect("the password reset is audited");
    assert_eq!(entry["username"].as_str().unwrap(), "carol");
}

#[tokio::test]
async fn unknown_expired_and_used_tokens_get_one_generic_answer() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    auth::create_user(&app.db, "carol", PASSWORD, false, true).await.unwrap();
    let carol_id = app.user_id("carol").await;

    let created = issue(&app, Some(&admin), json!("carol")).await;
    let token = created.body["token"].as_str().unwrap().to_owned();

    // An unknown token and a forged one are indistinguishable…
    let unknown = exchange(&app, "cr_nonsense", NEW_PASSWORD, "10.0.0.3:4001").await;
    let forged = exchange(&app, &format!("cr_{}", "x".repeat(43)), NEW_PASSWORD, "10.0.0.3:4001").await;
    // …as are an expired and a used one: the exchange is not an oracle.
    let expired = {
        // Expire the row directly (the TTL is server-set, so only the database
        // can do this — which is exactly what an expired token looks like).
        let rows = reset_rows(&app, carol_id).await;
        use sea_orm::ActiveModelTrait;
        let am = resets::ActiveModel { id: Set(rows[0].id), expires_at: Set(1), ..Default::default() };
        am.update(&app.db).await.unwrap();
        exchange(&app, &token, NEW_PASSWORD, "10.0.0.3:4001").await
    };
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(forged.status, expired.status);
    assert_eq!(forged.status, StatusCode::BAD_REQUEST);
    for r in [&unknown, &forged, &expired] {
        assert_eq!(r.body["error"]["message"].as_str().unwrap(), "Invalid or expired reset token.");
    }
    // Expiry did not consume anything: the row is untouched, still redeemable
    // once its window is reopened (it is not — but the failure left no trace).
    let rows = reset_rows(&app, carol_id).await;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].used_at.is_none());
}

#[tokio::test]
async fn a_rejected_password_does_not_burn_the_token() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    auth::create_user(&app.db, "carol", PASSWORD, false, true).await.unwrap();
    let carol_id = app.user_id("carol").await;

    let created = issue(&app, Some(&admin), json!("carol")).await;
    let token = created.body["token"].as_str().unwrap().to_owned();

    // Server-side validation is the authority: a password the policy rejects
    // (too similar to the username, too short) is refused…
    assert_eq!(exchange(&app, &token, "carol", "10.0.0.4:4001").await.status, StatusCode::BAD_REQUEST);
    assert_eq!(exchange(&app, &token, "short", "10.0.0.4:4001").await.status, StatusCode::BAD_REQUEST);
    // …and the token survives: the owner can still redeem it with a valid one.
    assert_eq!(exchange(&app, &token, NEW_PASSWORD, "10.0.0.4:4001").await.status, StatusCode::NO_CONTENT);
    assert!(reset_rows(&app, carol_id).await[0].used_at.is_some());
    assert_eq!(app.login_as("carol", NEW_PASSWORD, "10.0.0.4:4002").await.status, StatusCode::OK);
}

#[tokio::test]
async fn exchange_rejects_cross_origin_requests() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    auth::create_user(&app.db, "carol", PASSWORD, false, true).await.unwrap();

    let created = issue(&app, Some(&admin), json!("carol")).await;
    let token = created.body["token"].as_str().unwrap().to_owned();

    let evil = app
        .send(
            Method::POST,
            EXCHANGE,
            Some(json!({"token": token, "new_password": NEW_PASSWORD})),
            None,
            &[("origin", "http://evil.example")],
        )
        .await;
    assert_eq!(evil.status, StatusCode::FORBIDDEN);
    // A same-origin request is not rejected by the origin check (it then fails
    // on its own terms, not on 403).
    let same = app
        .send(
            Method::POST,
            EXCHANGE,
            Some(json!({"token": "cr_nope", "new_password": NEW_PASSWORD})),
            None,
            &[("origin", "http://localhost:8000")],
        )
        .await;
    assert_eq!(same.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn issuance_and_exchange_are_rate_limited_per_address() {
    // `AdminConfig` is `#[non_exhaustive]`: build it from `Default` and set the fields.
    let mut config = AdminConfig::default();
    config.login_attempts_per_ip = 3;
    let app = TestApp::with_config(config).await;
    let admin = app.login().await;
    let ip_a = "10.9.8.7:4321";
    let ip_b = "10.9.8.8:4321";

    // Issuance: the budget is per client address…
    for _ in 0..3 {
        let r = app
            .send(
                Method::POST,
                ISSUE,
                Some(json!({"username": "admin"})),
                Some(&admin),
                &[("x-test-ip", ip_a)],
            )
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    }
    let blocked = app
        .send(Method::POST, ISSUE, Some(json!({"username": "admin"})), Some(&admin), &[("x-test-ip", ip_a)])
        .await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(blocked.headers.get(header::RETRY_AFTER).is_some());
    // …and a different client address has its own budget.
    assert_eq!(
        app.send(
            Method::POST,
            ISSUE,
            Some(json!({"username": "admin"})),
            Some(&admin),
            &[("x-test-ip", ip_b)]
        )
        .await
        .status,
        StatusCode::CREATED
    );

    // Exchange: failed redemptions are rate-limited per address too (the login
    // limiter's precedent — fail closed: once spent, even a valid credential is
    // refused until the window slides).
    auth::create_user(&app.db, "carol", PASSWORD, false, true).await.unwrap();
    let created = issue(&app, Some(&admin), json!("carol")).await;
    let token = created.body["token"].as_str().unwrap().to_owned();
    let ip_c = "10.9.8.9:4321";
    for _ in 0..3 {
        assert_eq!(exchange(&app, "cr_nonsense", NEW_PASSWORD, ip_c).await.status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(exchange(&app, &token, NEW_PASSWORD, ip_c).await.status, StatusCode::TOO_MANY_REQUESTS);
    // A successful exchange resets that address's budget (login precedent)…
    assert_eq!(exchange(&app, &token, NEW_PASSWORD, ip_b).await.status, StatusCode::NO_CONTENT);
    assert_eq!(exchange(&app, "cr_nonsense", NEW_PASSWORD, ip_b).await.status, StatusCode::BAD_REQUEST);
    // …so the next three failures are accepted again before the 429.
    for _ in 0..2 {
        assert_eq!(exchange(&app, "cr_nonsense", NEW_PASSWORD, ip_b).await.status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(exchange(&app, "cr_nonsense", NEW_PASSWORD, ip_b).await.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn the_exchange_route_is_public_but_never_leaks_who_exists() {
    // The exchange is anonymous by design (it carries no ambient credential),
    // so it must not confirm an account exists through any other channel: a
    // valid token for a deactivated account still resets (the account stays
    // deactivated and cannot sign in), and every failure path answers the same
    // generic 400.
    let app = TestApp::new().await;
    let admin = app.login().await;
    auth::create_user(&app.db, "carol", PASSWORD, false, true).await.unwrap();
    let carol_id = app.user_id("carol").await;

    let created = issue(&app, Some(&admin), json!("carol")).await;
    let token = created.body["token"].as_str().unwrap().to_owned();

    // Deactivate the owner after issuance: redemption still succeeds at the
    // storage layer…
    {
        use sea_orm::ActiveModelTrait;
        let am = auth::user::ActiveModel { id: Set(carol_id), is_active: Set(false), ..Default::default() };
        am.update(&app.db).await.unwrap();
    }
    assert_eq!(exchange(&app, &token, NEW_PASSWORD, "10.0.0.5:4001").await.status, StatusCode::NO_CONTENT);
    // …but the account cannot sign in while deactivated.
    assert_eq!(app.login_as("carol", NEW_PASSWORD, "10.0.0.5:4002").await.status, StatusCode::UNAUTHORIZED);
}
