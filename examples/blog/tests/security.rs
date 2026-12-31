//! Authentication, authorization, CSRF, rate limiting and header tests.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use caravel_admin::permissions::{self, Action};
use caravel_admin::{AdminConfig, auth};
use common::{PASSWORD, TestApp};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, IntoActiveModel, PaginatorTrait,
    QueryFilter,
};
use serde_json::json;

const POSTS: &str = "/admin/api/models/posts/records";

#[tokio::test]
async fn accounts_are_private_conditional_and_audited() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let viewer = app.restricted_session("reader").await;
    let path = "/admin/api/users";
    assert_eq!(app.get(path, None).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.get(path, Some(&viewer)).await.status, StatusCode::FORBIDDEN);
    assert_eq!(app.get("/admin/api/users/999999", Some(&admin)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(app.get("/admin/api/users/999999", Some(&viewer)).await.status, StatusCode::FORBIDDEN);
    assert_eq!(
        app.post(path, json!({"username":"bad!", "password": PASSWORD}), Some(&admin)).await.status,
        StatusCode::BAD_REQUEST
    );
    let created = app.post(path, json!({"username":"operator", "password": PASSWORD}), Some(&admin)).await;
    assert_eq!(created.status, StatusCode::CREATED);
    let id = created.body["id"].as_i64().unwrap();
    let url = format!("{path}/{id}");
    let initial = app.get(&url, Some(&admin)).await;
    let etag = initial.headers.get(header::ETAG).unwrap().to_str().unwrap();
    let edit = json!({"is_active":false,"grants":[{"model":"posts","action":"view"}]});
    assert_eq!(
        app.send(Method::PUT, &url, Some(edit.clone()), Some(&admin), &[]).await.status,
        StatusCode::PRECONDITION_REQUIRED
    );
    assert_eq!(
        app.send(
            Method::PUT,
            &url,
            Some(json!({"is_active":false,"grants":[{"model":"secret","action":"view"}]})),
            Some(&admin),
            &[("if-match", etag)]
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.send(Method::PUT, &url, Some(edit.clone()), Some(&viewer), &[("if-match", etag)]).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.send(Method::PUT, &url, Some(edit.clone()), Some(&admin), &[("if-match", etag)]).await.status,
        StatusCode::OK
    );
    assert_eq!(
        app.send(Method::PUT, &url, Some(edit), Some(&admin), &[("if-match", etag)]).await.status,
        StatusCode::PRECONDITION_FAILED
    );
    let updated = app.get(&url, Some(&admin)).await;
    let tag = updated.headers.get(header::ETAG).unwrap().to_str().unwrap();
    let reset_url = format!("{url}/password");
    assert_eq!(
        app.send(
            Method::PUT,
            &reset_url,
            Some(json!({"new_password":"short"})),
            Some(&admin),
            &[("if-match", tag)]
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.send(
            Method::PUT,
            &reset_url,
            Some(json!({"new_password":"replacement strong secret"})),
            Some(&admin),
            &[("if-match", tag)]
        )
        .await
        .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        app.send(
            Method::PUT,
            &reset_url,
            Some(json!({"new_password":"replacement strong secret"})),
            Some(&admin),
            &[("if-match", tag)]
        )
        .await
        .status,
        StatusCode::PRECONDITION_FAILED
    );
    let audit = app.get("/admin/api/audit", Some(&admin)).await;
    assert!(audit.body["results"].as_array().unwrap().iter().any(|e| e["event"] == "user_updated"));
}

/// A non-staff account signs in successfully, but every `/admin/` route is a 403 with its
/// valid session (ADR-0021). The lockout is per-account: the administrator is unaffected.
#[tokio::test]
async fn non_staff_sessions_are_locked_out_of_the_admin_surface() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let outsider = app.nonstaff_session("outsider").await;

    for path in ["/admin/api/models", "/admin/api/users", "/admin/api/audit", "/admin/api/session"] {
        assert_eq!(app.get(path, Some(&outsider)).await.status, StatusCode::FORBIDDEN, "GET {path}");
    }
    assert_eq!(app.get(POSTS, Some(&outsider)).await.status, StatusCode::FORBIDDEN);
    // Writes are refused too — the gate is on the session, not the method.
    assert_eq!(
        app.post(POSTS, json!({"title": "locked out"}), Some(&outsider)).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.send(Method::PUT, "/admin/api/users/1", Some(json!({"is_active": false})), Some(&outsider), &[])
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    // The one exception (ADR-0029): everyone can end their own session, with the CSRF token as always.
    let no_token = app.send_cookie_only(Method::POST, "/admin/api/logout", None, &outsider.cookie, &[]).await;
    assert_eq!(no_token.status, StatusCode::FORBIDDEN);
    assert_eq!(app.get("/admin/api/session", Some(&outsider)).await.status, StatusCode::FORBIDDEN, "alive");
    let r = app.send(Method::POST, "/admin/api/logout", None, Some(&outsider), &[]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(app.get("/admin/api/session", Some(&outsider)).await.status, StatusCode::UNAUTHORIZED, "gone");
    // Nothing was written through the refused requests.
    assert_eq!(blog::post::Entity::find().count(&app.db).await.unwrap(), 0);
    // The lockout is per-account, not global.
    assert_eq!(app.get(POSTS, Some(&admin)).await.status, StatusCode::OK);
}

#[tokio::test]
async fn password_changes_require_current_password_and_a_version() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let old = app.get("/admin/api/account", Some(&admin)).await;
    let etag = old.headers.get(header::ETAG).unwrap().to_str().unwrap();
    let url = "/admin/api/account/password";
    let body = json!({"current_password": "wrong password", "new_password": "a safe updated secret"});
    assert_eq!(
        app.send(Method::PUT, url, Some(body), Some(&admin), &[("if-match", etag)]).await.status,
        StatusCode::FORBIDDEN
    );
    let body = json!({"current_password": PASSWORD, "new_password": "a safe updated secret"});
    assert_eq!(
        app.send(Method::PUT, url, Some(body.clone()), Some(&admin), &[]).await.status,
        StatusCode::PRECONDITION_REQUIRED
    );
    assert_eq!(
        app.send(Method::PUT, url, Some(body.clone()), Some(&admin), &[("if-match", etag)]).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        app.send(
            Method::PUT,
            url,
            Some(
                json!({"current_password": "a safe updated secret", "new_password": "another updated secret"})
            ),
            Some(&admin),
            &[("if-match", etag)]
        )
        .await
        .status,
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(app.login_as("admin", PASSWORD, "10.0.0.71:1").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.login_as("admin", "a safe updated secret", "10.0.0.72:1").await.status, StatusCode::OK);
}

#[tokio::test]
async fn password_change_current_password_verification_is_rate_limited() {
    // M6-02 audit: a stolen session must not become an unlimited Argon2id-verification oracle.
    // The budget is per account (keyed by user id), shared in shape with the login limiters.
    let mut cfg = AdminConfig::default();
    cfg.login_attempts_per_user = 3;
    cfg.login_window = Duration::from_secs(600);
    let app = TestApp::with_config(cfg).await;
    let admin = app.login().await;
    let etag = app
        .get("/admin/api/account", Some(&admin))
        .await
        .headers
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .expect("account response carries an ETag");
    let url = "/admin/api/account/password";
    let body = json!({"current_password": "wrong password", "new_password": "a safe updated secret"});
    // The first `login_attempts_per_user` guesses reach the verifier and are refused as 403...
    for i in 0..3 {
        let r = app
            .send(Method::PUT, url, Some(body.clone()), Some(&admin), &[("if-match", etag.as_str())])
            .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "attempt {i}");
    }
    // ...and the next one is refused before any password verification happens.
    let r = app.send(Method::PUT, url, Some(body), Some(&admin), &[("if-match", etag.as_str())]).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers.contains_key(header::RETRY_AFTER));
}

#[tokio::test]
async fn failed_audit_insert_rolls_back_account_creation() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    {
        use sea_orm::ConnectionTrait;
        if app.db.get_database_backend() == sea_orm::DatabaseBackend::Sqlite {
            app.db.execute_unprepared("CREATE TRIGGER reject_account_audit BEFORE INSERT ON admin_audit_log WHEN NEW.event = 'user_created' BEGIN SELECT RAISE(FAIL, 'test rejection'); END;").await.unwrap();
        } else {
            app.db.execute_unprepared("CREATE FUNCTION reject_account_audit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.event = 'user_created' THEN RAISE EXCEPTION 'test rejection'; END IF; RETURN NEW; END $$;").await.unwrap();
            app.db.execute_unprepared("CREATE TRIGGER reject_account_audit BEFORE INSERT ON admin_audit_log FOR EACH ROW EXECUTE FUNCTION reject_account_audit();").await.unwrap();
        }
        let failed = app
            .post("/admin/api/users", json!({"username":"rollback","password":PASSWORD}), Some(&admin))
            .await;
        assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(
            !app.get("/admin/api/users", Some(&admin)).await.body["results"]
                .as_array()
                .unwrap()
                .iter()
                .any(|u| u["username"] == "rollback")
        );
    }
}

#[tokio::test]
async fn failed_audit_insert_rolls_back_admin_and_rest_mutations() {
    use sea_orm::{ConnectionTrait, EntityTrait, PaginatorTrait};
    let app = TestApp::new().await;
    let admin = app.login().await;
    let payload = json!({"title":"Original","content":"first","published":false});
    let created = app.post(POSTS, payload.clone(), Some(&admin)).await;
    assert_eq!(created.status, StatusCode::CREATED);
    let id = created.body["id"].as_i64().unwrap();
    let admin_url = format!("{POSTS}/{id}");
    let rest_url = format!("/api/v1/posts/{id}");
    if app.db.get_database_backend() == sea_orm::DatabaseBackend::Sqlite {
        app.db.execute_unprepared("CREATE TRIGGER reject_model_audit BEFORE INSERT ON admin_audit_log WHEN NEW.event IN ('create', 'update', 'delete') BEGIN SELECT RAISE(FAIL, 'test rejection'); END;").await.unwrap();
    } else {
        app.db.execute_unprepared("CREATE FUNCTION reject_model_audit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.event IN ('create', 'update', 'delete') THEN RAISE EXCEPTION 'test rejection'; END IF; RETURN NEW; END $$;").await.unwrap();
        app.db.execute_unprepared("CREATE TRIGGER reject_model_audit BEFORE INSERT ON admin_audit_log FOR EACH ROW EXECUTE FUNCTION reject_model_audit();").await.unwrap();
    }
    for path in [POSTS, "/api/v1/posts"] {
        let body = if path == POSTS {
            json!({"title":"Rolled back","content":"no","published":false})
        } else {
            json!({"title":"Rolled back","content":"no"})
        };
        let failed = app.post(path, body, Some(&admin)).await;
        assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR, "{path}: {:?}", failed.body);
    }
    assert_eq!(blog::post::Entity::find().count(&app.db).await.unwrap(), 1);
    for path in [&admin_url, &rest_url] {
        let tag = app.etag(path, &admin).await;
        let failed = app
            .send(Method::PATCH, path, Some(json!({"title":"Changed"})), Some(&admin), &[("if-match", &tag)])
            .await;
        assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR, "{path}: {:?}", failed.body);
        assert_eq!(app.get(&admin_url, Some(&admin)).await.body["title"], "Original");
        let failed = app.send(Method::DELETE, path, None, Some(&admin), &[("if-match", &tag)]).await;
        assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR, "{path}: {:?}", failed.body);
        assert_eq!(app.get(&admin_url, Some(&admin)).await.body["title"], "Original");
    }
    for bulk in [format!("{POSTS}/bulk"), "/api/v1/posts/bulk".to_owned()] {
        let tag = app.etag(&admin_url, &admin).await;
        let failed = app
            .send(
                Method::PATCH,
                &bulk,
                Some(json!({"items": [{"id": id, "etag": tag}], "changes": {"title": "Bulk changed"}})),
                Some(&admin),
                &[],
            )
            .await;
        assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR, "{bulk}: {:?}", failed.body);
        assert_eq!(app.get(&admin_url, Some(&admin)).await.body["title"], "Original");

        let tag = app.etag(&admin_url, &admin).await;
        let failed = app
            .send(Method::DELETE, &bulk, Some(json!({"items": [{"id": id, "etag": tag}]})), Some(&admin), &[])
            .await;
        assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR, "{bulk}: {:?}", failed.body);
        assert_eq!(app.get(&admin_url, Some(&admin)).await.body["title"], "Original");
    }
}

#[tokio::test]
async fn unauthenticated_requests_are_rejected_everywhere() {
    let app = TestApp::new().await;
    let reqs = [
        (Method::GET, "/admin/api/session"),
        (Method::GET, "/admin/api/models"),
        (Method::GET, "/admin/api/models/posts"),
        (Method::GET, POSTS),
        (Method::GET, "/admin/api/models/posts/export"),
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
async fn nested_writes_are_allowlisted_validated_and_permission_gated() {
    let app = common::related::app().await;
    let s = app.restricted_session("writer").await;
    permissions::grant(&app.db, "writer", "authors", &[Action::View, Action::Add]).await.unwrap();
    let authors = "/admin/api/models/authors/records";

    // Shape errors on the declared relation: not an array, an array of
    // non-objects, and more items than the bulk bound. All 422, nothing written.
    let r = app.post(authors, json!({"name": "Ada", "books": {}}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", r.body);
    let r = app.post(authors, json!({"name": "Ada", "books": 5}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = app.post(authors, json!({"name": "Ada", "books": ["x", null]}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let over: Vec<_> = (0..101).map(|_| json!({"title": "b"})).collect();
    let r = app.post(authors, json!({"name": "Ada", "books": over}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(app.get(&format!("{authors}?per_page=1"), Some(&s)).await.body["total"], 0);

    // A nested key that was never declared is just an unknown parent field.
    let r = app.post(authors, json!({"name": "Ada", "novels": [{"title": "N"}]}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);

    // The child guard passes only for a caller allowed to add the child.
    permissions::grant(&app.db, "writer", "books", &[Action::View, Action::Add]).await.unwrap();

    // Nested-inside-nested: the child adapter's own field validation rejects a
    // nested key inside a child object (depth-1 rule).
    let r = app.post(authors, json!({"name": "Ada", "books": [{"title": "X", "books": []}]}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", r.body);

    // Permission matrix for the child: the guard runs before anything is
    // written. View but no Add on books -> 403; no View at all -> 404.
    let r = app.post(authors, json!({"name": "Ada", "books": [{"title": "X"}]}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);

    let s2 = app.restricted_session("onlooker").await;
    permissions::grant(&app.db, "onlooker", "authors", &[Action::View, Action::Add]).await.unwrap();
    // books is not even viewable for onlooker: 404, as for every other
    // unviewable model.
    let r = app.post(authors, json!({"name": "Zed", "books": [{"title": "X"}]}), Some(&s2)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    permissions::grant(&app.db, "onlooker", "books", &[Action::View]).await.unwrap();
    // Viewable but no Add: 403.
    let r = app.post(authors, json!({"name": "Zed", "books": [{"title": "X"}]}), Some(&s2)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // Updates never accept the nested key, whatever the grants: the update path
    // validates the body against the parent's fields only, so the nested key is
    // an unknown field there (422, not a permission error).
    permissions::grant(&app.db, "writer", "authors", &[Action::Change]).await.unwrap();
    let ada =
        app.post(authors, json!({"name": "Up", "books": []}), Some(&s)).await.body["id"].as_i64().unwrap();
    let r = app
        .write_fresh(
            Method::PATCH,
            &format!("/admin/api/models/authors/records/{ada}"),
            Some(json!({"name": "Up2", "books": [{"title": "X"}]})),
            &s,
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn login_logout_and_session_cookie_attributes() {
    let app = TestApp::new().await;
    let r = app.login_as("admin", PASSWORD, "10.0.0.1:1").await;
    assert_eq!(r.status, StatusCode::OK);
    let cookie = r.headers.get(header::SET_COOKIE).unwrap().to_str().unwrap().to_owned();
    // The blog widens the cookie to `/` so the REST API (/api/v1) accepts the same session; the framework default is /admin.
    for attr in ["HttpOnly", "SameSite=Lax", "Path=/;", "Max-Age="] {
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
    // `AdminConfig` is `#[non_exhaustive]`: build it from `Default` and set the fields.
    let mut cfg = AdminConfig::default();
    cfg.secure_cookies = true;
    let app = TestApp::with_config(cfg).await;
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
    // REST CORS is disabled until origins are explicitly configured; a malicious Origin
    // never gains browser read access through a preflight or a regular response.
    let preflight = app
        .send(
            Method::OPTIONS,
            "/api/v1/posts",
            None,
            None,
            &[("origin", "https://evil.example"), ("access-control-request-method", "GET")],
        )
        .await;
    assert!(preflight.headers.get("access-control-allow-origin").is_none());
    let read =
        app.send(Method::GET, "/api/v1/posts", None, Some(&s), &[("origin", "https://evil.example")]).await;
    assert!(read.headers.get("access-control-allow-origin").is_none());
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
    // `AdminConfig` is `#[non_exhaustive]`: build it from `Default` and set the fields.
    let mut cfg = AdminConfig::default();
    cfg.login_attempts_per_user = 3;
    cfg.login_attempts_per_ip = 6;
    cfg.login_window = Duration::from_secs(600);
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
    for uri in ["/admin/api/models", "/admin/api/nonexistent", "/admin/", "/api/posts", "/", "/posts/999999"]
    {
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

#[tokio::test]
async fn groups_are_private_conditional_audited_and_effective_immediately() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let viewer = app.restricted_session("reader").await;
    let reader_id = app.user_id("reader").await;
    let path = "/admin/api/groups";
    // 401 / 403 / 404 matrix.
    assert_eq!(app.get(path, None).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.get(path, Some(&viewer)).await.status, StatusCode::FORBIDDEN);
    assert_eq!(app.get("/admin/api/groups/999999", Some(&admin)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(app.get("/admin/api/groups/999999", Some(&viewer)).await.status, StatusCode::FORBIDDEN);
    assert_eq!(app.post(path, json!({"name":"editors"}), Some(&viewer)).await.status, StatusCode::FORBIDDEN);
    // Hostile and invalid names.
    for bad in ["", "Editors", "ed itors", "../etc", &"x".repeat(101)] {
        assert_eq!(
            app.post(path, json!({"name": bad}), Some(&admin)).await.status,
            StatusCode::BAD_REQUEST,
            "{bad:?}"
        );
    }
    assert_eq!(
        app.post(path, json!({"name":"editors","extra":1}), Some(&admin)).await.status,
        StatusCode::BAD_REQUEST
    );
    let created = app.post(path, json!({"name":"editors"}), Some(&admin)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    assert!(created.headers.contains_key(header::ETAG));
    assert_eq!(created.body["grants"], json!([]));
    assert_eq!(created.body["members"], json!([]));
    assert_eq!(
        app.post(path, json!({"name":"editors"}), Some(&admin)).await.status,
        StatusCode::BAD_REQUEST,
        "dup"
    );
    let id = created.body["id"].as_i64().unwrap();
    let url = format!("{path}/{id}");
    let etag = app.etag(&url, &admin).await;
    let edit = json!({"grants":[{"model":"posts","action":"view"}],"members":[reader_id]});
    // Conditional writes.
    assert_eq!(
        app.send(Method::PUT, &url, Some(edit.clone()), Some(&admin), &[]).await.status,
        StatusCode::PRECONDITION_REQUIRED
    );
    assert_eq!(
        app.send(Method::PUT, &url, Some(edit.clone()), Some(&viewer), &[("if-match", &etag)]).await.status,
        StatusCode::FORBIDDEN
    );
    for hostile in [
        json!({"grants":[{"model":"secret","action":"view"}],"members":[]}),
        json!({"grants":[{"model":"posts","action":"own"}],"members":[]}),
        json!({"grants":[{"model":"posts; DROP TABLE posts","action":"view"}],"members":[]}),
        json!({"grants":[],"members":[999999]}),
        json!({"grants":[],"members":["reader"]}),
    ] {
        let r =
            app.send(Method::PUT, &url, Some(hostile.clone()), Some(&admin), &[("if-match", &etag)]).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{hostile}");
    }
    // Before: the reader cannot even see the model.
    assert_eq!(app.get(POSTS, Some(&viewer)).await.status, StatusCode::NOT_FOUND);
    let updated = app.send(Method::PUT, &url, Some(edit.clone()), Some(&admin), &[("if-match", &etag)]).await;
    assert_eq!(updated.status, StatusCode::OK, "{:?}", updated.body);
    assert_eq!(updated.body["grants"], json!([{"model":"posts","action":"view"}]));
    assert_eq!(updated.body["members"][0]["username"], "reader");
    // Stale version is refused; the group grant is effective on the member's next request.
    assert_eq!(
        app.send(Method::PUT, &url, Some(edit), Some(&admin), &[("if-match", &etag)]).await.status,
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(app.get(POSTS, Some(&viewer)).await.status, StatusCode::OK);
    assert_eq!(
        app.post(POSTS, json!({"title":"x","content":"y"}), Some(&viewer)).await.status,
        StatusCode::FORBIDDEN
    );
    // Listing shows grants and members.
    let list = app.get(path, Some(&admin)).await;
    assert_eq!(list.body["results"][0]["name"], "editors");
    assert_eq!(list.body["results"][0]["members"].as_array().unwrap().len(), 1);
    // Delete: 428 without a version, 403 for the viewer, 204, then everything is gone.
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&admin), &[]).await.status,
        StatusCode::PRECONDITION_REQUIRED
    );
    let fresh = app.etag(&url, &admin).await;
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&viewer), &[("if-match", &fresh)]).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&admin), &[("if-match", &etag)]).await.status,
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        app.send(Method::DELETE, &url, None, Some(&admin), &[("if-match", &fresh)]).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(app.get(&url, Some(&admin)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        app.get(POSTS, Some(&viewer)).await.status,
        StatusCode::NOT_FOUND,
        "grant gone with the group"
    );
    assert!(app.get(path, Some(&admin)).await.body["results"].as_array().unwrap().is_empty());
    let audit = app.get("/admin/api/audit", Some(&admin)).await;
    let events: Vec<&str> =
        audit.body["results"].as_array().unwrap().iter().filter_map(|e| e["event"].as_str()).collect();
    for expected in ["group_created", "group_updated", "group_deleted"] {
        assert!(events.contains(&expected), "{expected} missing from {events:?}");
    }
    let detail = audit.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"] == "group_updated")
        .map(|e| e["detail"].to_string())
        .unwrap();
    assert!(detail.contains("\"reader\"") && !detail.contains("password"), "{detail}");
}

/// The public comment form is the one write open to everybody. The full matrix is in `tests/pages.rs`.
#[tokio::test]
async fn hostile_comment_forms_are_refused_and_nothing_is_stored() {
    let app = TestApp::new().await;
    let id = app.add_post("Hello", "World", true).await;
    let draft = app.add_post("Secret plans", "Not yet", false).await;
    let admin = app.login().await;
    let other = app.nonstaff_session("other").await;
    let url = format!("/posts/{id}/comments");
    let cookie = Some(admin.cookie.as_str());
    let with = |token: &str, rest: &str| format!("csrf_token={token}&{rest}");
    let stored = async || blog::comment::Entity::find().count(&app.db).await.unwrap();

    // The session's CSRF token: missing, wrong, another session's, or in the URL.
    let in_query = format!("{url}?csrf_token={}", admin.csrf);
    for (uri, body) in [
        (&url, "body=x".to_owned()),
        (&url, with("0", "body=x")),
        (&url, with(&other.csrf, "body=x")),
        (&in_query, "body=x".to_owned()),
    ] {
        let r = app.post_form(uri, body, cookie, &[]).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{uri}");
        assert!(!r.html().contains(&admin.csrf));
    }
    // Another site, with and without a session.
    let evil = [("origin", "http://evil.test")];
    let r = app.post_form(&url, with(&admin.csrf, "body=x"), cookie, &evil).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = app.post_form(&url, "author=a&body=x", None, &evil).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // Bodies that are no form.
    let long = format!("author=a&body={}", "x".repeat(2 * 1024 * 1024));
    for (body, content_type, status) in [
        (r#"{"author":"a","body":"x"}"#, "application/json", StatusCode::UNSUPPORTED_MEDIA_TYPE),
        ("author=a&body=%FF", "application/x-www-form-urlencoded", StatusCode::BAD_REQUEST),
        (&long, "application/x-www-form-urlencoded", StatusCode::PAYLOAD_TOO_LARGE),
        // Mass assignment, duplicates and NUL.
        ("author=a&body=x&post_id=1", "application/x-www-form-urlencoded", StatusCode::UNPROCESSABLE_ENTITY),
        (
            "author=a&body=x&signed_in=1",
            "application/x-www-form-urlencoded",
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        ("author=a&author=b&body=x", "application/x-www-form-urlencoded", StatusCode::UNPROCESSABLE_ENTITY),
        ("author=a&body=x%00", "application/x-www-form-urlencoded", StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        let r = app.post_form(&url, body.to_owned(), None, &[("content-type", content_type)]).await;
        assert_eq!(r.status, status, "{}", &body[..body.len().min(40)]);
    }
    // A signed-in visitor cannot sign with another name, and a draft cannot be commented on (or detected).
    let r = app.post_form(&url, with(&admin.csrf, "author=other&body=x"), cookie, &[]).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = app.post_form(&format!("/posts/{draft}/comments"), "author=a&body=x", None, &[]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(stored().await, 0);

    // Script in every field is stored as text and shown as text.
    let script = "%3Cscript%3Ealert(1)%3C%2Fscript%3E";
    let r = app
        .post_form(&url, format!("author={script}&body={script}"), None, &[("x-test-ip", "10.4.0.1:1")])
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(stored().await, 1);
    let page = app.get(&format!("/posts/{id}"), None).await;
    assert!(!page.html().contains("<script"), "{}", page.html());
    assert_eq!(page.html().matches("&lt;script&gt;alert(1)").count(), 2);
}

const MATCHING: &str = "/admin/api/models/posts/records/bulk/matching";

#[tokio::test]
async fn bulk_operations_on_every_match_refuse_hostile_queries_and_missing_preconditions() {
    let app = TestApp::new().await;
    let s = app.login().await;
    for title in ["100% sure", "a_b", "plain"] {
        app.post(POSTS, json!({"title": title, "content": "c", "published": false}), Some(&s)).await;
    }
    let tag = app.etag(MATCHING, &s).await;
    let changes = || Some(json!({"changes": {"published": true}}));

    // Outside the list's allowlist, malformed, or meaningless for a whole set: refused, not ignored, because
    // an ignored filter would widen the set.
    let long = format!("q={}", "x".repeat(501));
    let many = (0..51).map(|_| "filter.published=true").collect::<Vec<_>>().join("&");
    for bad in [
        "filter.title=plain",
        "filter.content=c",
        "filter.nope=1",
        "filter.=1",
        "filter.published=maybe",
        "filter.published=",
        "filter.published__gte=true",
        "filter.published%27%20OR%201=1",
        "Q=plain",
        "search=plain",
        "q=plain&q=sure",
        "q=%00",
        "page=1",
        "per_page=1",
        "sort=id",
        "ids=1",
        &long,
        &many,
    ] {
        let uri = format!("{MATCHING}?{bad}");
        for (m, body) in [(Method::GET, None), (Method::PATCH, changes()), (Method::DELETE, None)] {
            let r = app.send(m.clone(), &uri, body, Some(&s), &[("if-match", &tag)]).await;
            assert_eq!(r.status, StatusCode::BAD_REQUEST, "{m} {bad}: {:?}", r.body);
        }
    }
    // SQL and LIKE metacharacters are text to search for.
    for (q, count) in [("%25", 0), ("_", 0), ("%27%20OR%201=1%20--", 0), ("%22%20OR%20%22", 0), ("plain", 1)]
    {
        let r = app.get(&format!("{MATCHING}?q={q}"), Some(&s)).await;
        assert_eq!((r.status, &r.body), (StatusCode::OK, &json!({"count": count})), "{q}");
    }

    // The precondition is mandatory and strict.
    for (m, body) in [(Method::PATCH, changes()), (Method::DELETE, None)] {
        let r = app.send(m.clone(), MATCHING, body.clone(), Some(&s), &[]).await;
        assert_eq!(r.status, StatusCode::PRECONDITION_REQUIRED, "{m}");
        for bad in ["*", "abc", "\"\"", &format!("{tag}, {tag}")] {
            let r = app.send(m.clone(), MATCHING, body.clone(), Some(&s), &[("if-match", bad)]).await;
            assert_eq!(r.status, StatusCode::BAD_REQUEST, "{m} {bad}");
        }
        // The ETag of another set, or of a record.
        let other = app.etag(&format!("{MATCHING}?q=plain"), &s).await;
        let record = app.etag(&format!("{POSTS}/1"), &s).await;
        for wrong in [other, record] {
            let r = app.send(m.clone(), MATCHING, body.clone(), Some(&s), &[("if-match", &wrong)]).await;
            assert_eq!(r.status, StatusCode::PRECONDITION_FAILED, "{m}");
        }
    }
    // The body is the allowlisted partial update and nothing else.
    for (body, status) in [
        (json!({"changes": {}}), StatusCode::BAD_REQUEST),
        (json!({}), StatusCode::BAD_REQUEST),
        (json!({"changes": {"published": true}, "items": []}), StatusCode::BAD_REQUEST),
        (json!({"changes": {"id": 7}}), StatusCode::UNPROCESSABLE_ENTITY),
        (json!({"changes": {"title": "x".repeat(201)}}), StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        let r = app.send(Method::PATCH, MATCHING, Some(body.clone()), Some(&s), &[("if-match", &tag)]).await;
        assert_eq!(r.status, status, "{body}: {:?}", r.body);
    }
    assert_eq!(app.etag(MATCHING, &s).await, tag, "nothing was written");
}

#[tokio::test]
async fn bulk_operations_on_every_match_need_a_session_csrf_and_both_grants() {
    let app = TestApp::new().await;
    let s = app.login().await;
    app.post(POSTS, json!({"title": "secret plan", "content": "c", "published": false}), Some(&s)).await;
    let tag = app.etag(MATCHING, &s).await;
    let writes = || [(Method::PATCH, Some(json!({"changes": {"published": true}}))), (Method::DELETE, None)];

    assert_eq!(app.get(MATCHING, None).await.status, StatusCode::UNAUTHORIZED);
    let wrong = common::Session { cookie: s.cookie.clone(), csrf: "0".repeat(64) };
    for (m, body) in writes() {
        let with = [("if-match", &*tag)];
        let r = app.send(m.clone(), MATCHING, body.clone(), None, &with).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m}");
        let r = app.send(m.clone(), MATCHING, body.clone(), Some(&wrong), &with).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "wrong token: {m}");
        let r = app.send_cookie_only(m.clone(), MATCHING, body.clone(), &s.cookie, &with).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "missing token: {m}");
        let r = app
            .send(m.clone(), MATCHING, body, Some(&s), &[("if-match", &tag), ("origin", "http://evil.test")])
            .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "foreign origin: {m}");
    }

    // Grants: (held, GET, PATCH, DELETE). Without `view` the set must not even be countable: the search would
    // answer questions about records the caller cannot read.
    let (ok, no, hidden) = (StatusCode::OK, StatusCode::FORBIDDEN, StatusCode::NOT_FOUND);
    for (name, held, expected) in [
        ("nobody", vec![], [hidden, hidden, hidden]),
        ("viewer", vec![Action::View], [ok, no, no]),
        ("changer", vec![Action::Change, Action::Delete], [hidden, hidden, hidden]),
        ("editor", vec![Action::View, Action::Change], [ok, ok, no]),
    ] {
        let u = app.restricted_session(name).await;
        permissions::grant(&app.db, name, "posts", &held).await.unwrap();
        let uri = format!("{MATCHING}?q=secret");
        assert_eq!(app.get(&uri, Some(&u)).await.status, expected[0], "{name}: GET");
        for ((m, body), expected) in writes().into_iter().zip(&expected[1..]) {
            let r = app.send(m.clone(), &uri, body, Some(&u), &[("if-match", &tag)]).await;
            assert_eq!(r.status, *expected, "{name}: {m}: {:?}", r.body);
        }
    }
    assert_eq!(app.get(&format!("{MATCHING}?q=secret"), Some(&s)).await.body["count"], 1);
}

#[tokio::test]
async fn failed_audit_insert_rolls_back_bulk_operations_on_every_match() {
    use sea_orm::ConnectionTrait;
    let app = TestApp::new().await;
    let s = app.login().await;
    for title in ["one", "two"] {
        app.post(POSTS, json!({"title": title, "content": "c", "published": false}), Some(&s)).await;
    }
    let tag = app.etag(MATCHING, &s).await;
    app.db.execute_unprepared("DROP TABLE admin_audit_log").await.unwrap();
    for (m, body) in [(Method::PATCH, Some(json!({"changes": {"published": true}}))), (Method::DELETE, None)]
    {
        let r = app.send(m.clone(), MATCHING, body, Some(&s), &[("if-match", &tag)]).await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{m}");
    }
    assert_eq!(app.etag(MATCHING, &s).await, tag, "both records are as they were");
}

#[tokio::test]
async fn audit_filters_refuse_unknown_repeated_and_malformed_parameters() {
    let app = TestApp::new().await;
    let s = app.login().await;
    // A failed login records whatever username was tried.
    for name in ["100%", "a_b", "' OR 1=1 --"] {
        app.login_as(name, "wrong password", "127.0.0.9:1").await;
    }
    let long = |name: &str, n: usize| format!("{name}={}", "x".repeat(n));
    for bad in [
        "actor=admin",
        "user=admin",
        "Username=admin",
        "filter.username=admin",
        "username__gte=a",
        "detail=x",
        "sort=at",
        "q=x",
        "username=admin&username=bob",
        "event=login&event=login",
        "page=1&page=2",
        "from=2026-01-01T00:00:00Z&from=2026-01-01T00:00:00Z",
        "username=",
        "model=",
        "event=",
        "from=",
        "username=%00",
        "event=a%0Ab",
        &long("username", 151),
        &long("model", 101),
        &long("event", 41),
        "from=yesterday",
        "from=1700000000",
        "from=2026-01-01",
        "from=2026-01-01T00:00:00",
        "from=2026-01-01T00:00:00+03:30", // the plus sign must be percent-encoded
        "from=2026-02-30T00:00:00Z",
        "to=2026-01-01T00:00:00Z%27%20OR%201=1",
        "from=2026-01-02T00:00:00Z&to=2026-01-01T00:00:00Z",
        "page=0",
        "page=-1",
        "page=18446744073709551615",
        "page=99999999999999999999",
        "per_page=101",
    ] {
        let r = app.get(&format!("/admin/api/audit?{bad}"), Some(&s)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}: {:?}", r.body);
        assert_eq!(r.body["error"]["code"], "bad_request");
    }
    // Metacharacters are compared as text: each finds its own entry and no other.
    for (value, total) in [
        ("100%25", 1),
        ("a_b", 1),
        ("%27%20OR%201=1%20--", 1),
        ("%25", 0),
        ("_", 0),
        ("%27;DROP%20TABLE%20x", 0),
    ] {
        let r = app.get(&format!("/admin/api/audit?username={value}"), Some(&s)).await;
        assert_eq!((r.status, &r.body["total"]), (StatusCode::OK, &json!(total)), "{value}");
    }

    // The rule for the page itself: superusers only, whatever the filters, and before they are looked at.
    let u = app.restricted_session("viewer").await;
    permissions::grant(&app.db, "viewer", "posts", &[Action::View]).await.unwrap();
    for query in ["username=viewer", "bogus=1"] {
        let uri = format!("/admin/api/audit?{query}");
        assert_eq!(app.get(&uri, Some(&u)).await.status, StatusCode::FORBIDDEN, "{query}");
        assert_eq!(app.get(&uri, None).await.status, StatusCode::UNAUTHORIZED, "{query}");
    }
}
