//! The Post REST API through the real router, a real database and the admin's real sessions.

mod common;

use axum::http::{Method, StatusCode, header};
use caravel_admin::permissions::{self, Action};
use common::{PASSWORD, Session, TestApp};
use sea_orm::{ConnectionTrait, EntityTrait, PaginatorTrait};
use serde_json::{Value, json};

const POSTS: &str = "/api/v1/posts";
const ADMIN_POSTS: &str = "/admin/api/models/posts/records";

fn valid() -> Value {
    json!({"title": "Hello", "content": "World"})
}

async fn write(app: &TestApp, m: Method, uri: &str, body: Option<Value>, s: &Session) -> common::Resp {
    let tag = app.etag(uri, s).await;
    app.send(m, uri, body, Some(s), &[("if-match", &tag)]).await
}

async fn publish(app: &TestApp, id: i64, s: &Session) -> common::Resp {
    let tag = app.etag(&format!("{POSTS}/{id}"), s).await;
    app.send(Method::POST, &format!("{POSTS}/{id}/publish"), None, Some(s), &[("if-match", &tag)]).await
}

async fn create(app: &TestApp, s: &Session, title: &str) -> i64 {
    let r = app.post(POSTS, json!({"title": title, "content": "c"}), Some(s)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    r.body["id"].as_i64().unwrap()
}

async fn user_with(app: &TestApp, name: &str, actions: &[Action]) -> Session {
    let s = app.restricted_session(name).await;
    if !actions.is_empty() {
        permissions::grant(&app.db, name, "posts", actions).await.unwrap();
    }
    s
}

#[tokio::test]
async fn crud_lifecycle_persists_to_the_database_the_admin_uses() {
    let app = TestApp::new().await;
    let s = app.login().await;

    let r = app.post(POSTS, valid(), Some(&s)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    let id = r.body["id"].as_i64().unwrap();
    assert_eq!((r.body["title"].as_str(), r.body["published"].as_bool()), (Some("Hello"), Some(false)));
    assert_eq!(r.headers[header::LOCATION], format!("posts/{id}"));

    // The very same row is visible through the admin API and through SeaORM directly.
    let item = format!("{POSTS}/{id}");
    let admin_view = app.get(&format!("{ADMIN_POSTS}/{id}"), Some(&s)).await;
    assert_eq!(admin_view.body["title"], "Hello");
    assert_eq!(blog::post::Entity::find().count(&app.db).await.unwrap(), 1);

    let r = write(&app, Method::PUT, &item, Some(json!({"title": "Replaced", "content": "new"})), &s).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!((r.body["title"].as_str(), r.body["content"].as_str()), (Some("Replaced"), Some("new")));

    let r = write(&app, Method::PATCH, &item, Some(json!({"content": "patched"})), &s).await;
    assert_eq!((r.body["title"].as_str(), r.body["content"].as_str()), (Some("Replaced"), Some("patched")));
    assert_eq!(
        app.get(&format!("{ADMIN_POSTS}/{id}"), Some(&s)).await.body["content"],
        "patched",
        "admin sees the REST change"
    );

    // And the other way round: an admin edit is visible to REST (and moves the ETag).
    let before = app.etag(&item, &s).await;
    let admin_tag = app.etag(&format!("{ADMIN_POSTS}/{id}"), &s).await;
    assert_eq!(before, admin_tag, "REST and admin compute the same ETag for the same row");
    let r = app
        .send(
            Method::PATCH,
            &format!("{ADMIN_POSTS}/{id}"),
            Some(json!({"title": "Admin edit"})),
            Some(&s),
            &[("if-match", &admin_tag)],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(app.get(&item, Some(&s)).await.body["title"], "Admin edit");
    let r = app
        .send(Method::PATCH, &item, Some(json!({"content": "stale"})), Some(&s), &[("if-match", &before)])
        .await;
    assert_eq!(
        r.status,
        StatusCode::PRECONDITION_FAILED,
        "a REST write with the pre-admin-edit ETag is refused"
    );

    let r = write(&app, Method::DELETE, &item, None, &s).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(app.get(&item, Some(&s)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(blog::post::Entity::find().count(&app.db).await.unwrap(), 0);
}

#[tokio::test]
async fn writes_appear_in_the_admin_audit_log() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let id = create(&app, &s, "audited").await;
    write(&app, Method::PATCH, &format!("{POSTS}/{id}"), Some(json!({"title": "audited 2"})), &s).await;
    let r = publish(&app, id, &s).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    write(&app, Method::DELETE, &format!("{POSTS}/{id}"), None, &s).await;

    let log = app.get("/admin/api/audit?per_page=100", Some(&s)).await;
    let text = log.body.to_string();
    let events: Vec<&str> =
        log.body["results"].as_array().unwrap().iter().filter_map(|e| e["event"].as_str()).collect();
    for e in ["create", "update", "action:publish", "delete"] {
        assert!(events.contains(&e), "{e} in {events:?}");
    }
    assert!(text.contains("\"via\":\"rest\""), "REST entries are marked: {text}");
    assert!(text.contains("audited 2"), "changes are recorded: {text}");
    assert!(!text.contains(&s.csrf) && !text.contains(PASSWORD), "no secrets in the log");
}

#[tokio::test]
async fn authentication_and_csrf() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let id = create(&app, &s, "p").await;
    let item = format!("{POSTS}/{id}");
    let tag = app.etag(&item, &s).await;

    // Anonymous: writes are 401 Problems.
    for (m, uri, body) in [
        (Method::POST, POSTS.to_owned(), Some(valid())),
        (Method::PUT, item.clone(), Some(valid())),
        (Method::PATCH, item.clone(), Some(json!({"title": "x"}))),
        (Method::DELETE, item.clone(), None),
        (Method::POST, format!("{item}/publish"), None),
    ] {
        let r = app.send(m.clone(), &uri, body, None, &[("if-match", &tag)]).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {uri}");
        assert_eq!(r.headers[header::CONTENT_TYPE], "application/problem+json");
    }

    // Cookie without CSRF token: every state-changing request is refused, nothing changes.
    for (m, uri, body) in [
        (Method::POST, POSTS.to_owned(), Some(valid())),
        (Method::PUT, item.clone(), Some(valid())),
        (Method::PATCH, item.clone(), Some(json!({"title": "x"}))),
        (Method::DELETE, item.clone(), None),
        (Method::POST, format!("{item}/publish"), None),
    ] {
        let r = app.send_cookie_only(m.clone(), &uri, body.clone(), &s.cookie, &[("if-match", &tag)]).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{m} {uri} without CSRF");
        let wrong = Session { cookie: s.cookie.clone(), csrf: "wrong".into() };
        let r = app.send(m.clone(), &uri, body.clone(), Some(&wrong), &[("if-match", &tag)]).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{m} {uri} wrong CSRF");
        let r = app
            .send(m.clone(), &uri, body, Some(&s), &[("if-match", &tag), ("origin", "http://evil.test")])
            .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{m} {uri} cross-origin");
    }
    assert_eq!(app.get(&item, Some(&s)).await.body["title"], "p");
    assert_eq!(blog::post::Entity::find().count(&app.db).await.unwrap(), 1);

    // Reads with the cookie alone work (safe method, no CSRF needed); garbage cookies are 401.
    let r = app.send_cookie_only(Method::GET, &item, None, &s.cookie, &[]).await;
    assert_eq!(r.status, StatusCode::OK);
    let r = app.send_cookie_only(Method::GET, &item, None, "caravel_admin_session=garbage", &[]).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    // After logout the session is dead for REST as well.
    app.send(Method::POST, "/admin/api/logout", None, Some(&s), &[]).await;
    assert_eq!(app.get(&item, Some(&s)).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn deactivated_users_lose_rest_access_immediately() {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set, ColumnTrait, QueryFilter};
    let app = TestApp::new().await;
    let s = user_with(&app, "temp", &[Action::View, Action::Add]).await;
    assert_eq!(app.post(POSTS, valid(), Some(&s)).await.status, StatusCode::CREATED);
    let u = caravel_admin::auth::user::Entity::find()
        .filter(caravel_admin::auth::user::Column::Username.eq("temp"))
        .one(&app.db)
        .await
        .unwrap()
        .unwrap();
    let mut a: caravel_admin::auth::user::ActiveModel = u.into();
    a.is_active = Set(false);
    a.update(&app.db).await.unwrap();
    assert_eq!(app.get(POSTS, Some(&s)).await.status, StatusCode::UNAUTHORIZED);
}

/// `is_staff` gates the admin surface only (ADR-0021): a non-staff account with grants
/// keeps full REST access, and the same session cannot touch the admin API.
#[tokio::test]
async fn rest_access_ignores_the_staff_flag() {
    let app = TestApp::new().await;
    let s = app.nonstaff_session("outsider").await;
    permissions::grant(&app.db, "outsider", "posts", &[Action::View, Action::Add]).await.unwrap();
    assert_eq!(app.post(POSTS, valid(), Some(&s)).await.status, StatusCode::CREATED);
    assert_eq!(app.get(POSTS, Some(&s)).await.status, StatusCode::OK);
    // The very same session is refused on the admin's copy of the same table.
    assert_eq!(app.get(ADMIN_POSTS, Some(&s)).await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn grants_are_the_admins_grants() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let id = create(&app, &admin, "secret draft").await;
    let item = format!("{POSTS}/{id}");

    // No grants at all: may read published posts only, may write nothing.
    let nobody = user_with(&app, "nobody", &[]).await;
    assert_eq!(app.get(POSTS, Some(&nobody)).await.body["count"], 0, "unpublished posts are out of scope");
    assert_eq!(
        app.get(&item, Some(&nobody)).await.status,
        StatusCode::NOT_FOUND,
        "…and do not exist for them"
    );
    let r = app.post(POSTS, valid(), Some(&nobody)).await;
    assert_eq!((r.status, r.body["code"].as_str()), (StatusCode::FORBIDDEN, Some("permission-denied")));
    let tag = app.etag(&item, &admin).await;
    for (m, uri, body) in [
        (Method::PUT, item.clone(), Some(valid())),
        (Method::PATCH, item.clone(), Some(json!({"title": "x"}))),
        (Method::DELETE, item.clone(), None),
        (Method::POST, format!("{item}/publish"), None),
    ] {
        let r = app.send(m.clone(), &uri, body, Some(&nobody), &[("if-match", &tag)]).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{m} {uri}");
    }

    // `view` shows everything but still writes nothing.
    let viewer = user_with(&app, "viewer", &[Action::View]).await;
    assert_eq!(app.get(POSTS, Some(&viewer)).await.body["count"], 1);
    assert_eq!(app.get(&item, Some(&viewer)).await.status, StatusCode::OK);
    assert_eq!(app.post(POSTS, valid(), Some(&viewer)).await.status, StatusCode::FORBIDDEN);

    // Each write verb needs its own grant: `add` is not `change` is not `delete`.
    let adder = user_with(&app, "adder", &[Action::View, Action::Add]).await;
    assert_eq!(app.post(POSTS, valid(), Some(&adder)).await.status, StatusCode::CREATED);
    let r = app
        .send(Method::PATCH, &item, Some(json!({"title": "x"})), Some(&adder), &[("if-match", &tag)])
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let editor = user_with(&app, "editor", &[Action::View, Action::Change]).await;
    let r = app
        .send(Method::PATCH, &item, Some(json!({"title": "edited"})), Some(&editor), &[("if-match", &tag)])
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    let tag = app.etag(&item, &editor).await;
    let r = app.send(Method::DELETE, &item, None, Some(&editor), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "change does not include delete");
    let deleter = user_with(&app, "deleter", &[Action::View, Action::Delete]).await;
    let r = app.send(Method::DELETE, &item, None, Some(&deleter), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);

    // A grant revoked in the admin takes effect on the next REST request.
    permissions::revoke(&app.db, "adder", "posts", &[Action::Add]).await.unwrap();
    assert_eq!(app.post(POSTS, valid(), Some(&adder)).await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn anonymous_callers_see_only_published_posts() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let draft = create(&app, &s, "draft").await;
    let live = create(&app, &s, "live").await;
    let r = publish(&app, live, &s).await;
    assert_eq!(r.status, StatusCode::OK);

    let list = app.get(POSTS, None).await;
    assert_eq!(list.status, StatusCode::OK);
    assert_eq!(list.body["count"], 1);
    assert_eq!(list.body["results"][0]["title"], "live");
    assert_eq!(app.get(&format!("{POSTS}/{live}"), None).await.status, StatusCode::OK);
    assert_eq!(app.get(&format!("{POSTS}/{draft}"), None).await.status, StatusCode::NOT_FOUND);
    // Filtering for drafts cannot widen the scope.
    assert_eq!(app.get(&format!("{POSTS}?published=false"), None).await.body["count"], 0);
    assert_eq!(app.get(&format!("{POSTS}?search=draft"), None).await.body["count"], 0);
    // The admin sees both.
    assert_eq!(app.get(POSTS, Some(&s)).await.body["count"], 2);
}

#[tokio::test]
async fn publish_action() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    let id = create(&app, &admin, "to publish").await;
    let url = format!("{POSTS}/{id}/publish");

    let editor = user_with(&app, "pub-editor", &[Action::View, Action::Change]).await;
    let viewer = user_with(&app, "pub-viewer", &[Action::View]).await;
    let tag = app.etag(&format!("{POSTS}/{id}"), &admin).await;
    assert_eq!(
        app.send(Method::POST, &url, None, Some(&viewer), &[("if-match", &tag)]).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.send(Method::POST, &url, None, Some(&admin), &[]).await.status,
        StatusCode::PRECONDITION_REQUIRED
    );
    assert_eq!(
        app.send(Method::POST, &url, None, Some(&admin), &[("if-match", "\"00\"")]).await.status,
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        app.get(&format!("{POSTS}/{id}"), Some(&admin)).await.body["published"],
        false,
        "refused calls changed nothing"
    );

    let r = app.send(Method::POST, &url, None, Some(&editor), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["published"], true);
    assert!(r.headers.contains_key(header::ETAG));
    assert_eq!(
        app.get(&format!("{ADMIN_POSTS}/{id}"), Some(&admin)).await.body["published"],
        true,
        "visible in the admin"
    );

    // Publishing twice is a conflict, not a silent no-op.
    let tag = app.etag(&format!("{POSTS}/{id}"), &admin).await;
    let r = app.send(Method::POST, &url, None, Some(&admin), &[("if-match", &tag)]).await;
    assert_eq!((r.status, r.body["code"].as_str()), (StatusCode::CONFLICT, Some("conflict")));

    // Business rule: no content, no publishing (content is blank-able in the admin).
    // (The admin refuses blank content, so seed such a legacy row straight into the table.)
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};
    let empty = blog::post::ActiveModel {
        title: Set("empty".into()),
        content: Set(" ".into()),
        published: Set(false),
        ..Default::default()
    }
    .insert(&app.db)
    .await
    .unwrap()
    .id;
    let tag = app.etag(&format!("{POSTS}/{empty}"), &admin).await;
    let r = app
        .send(Method::POST, &format!("{POSTS}/{empty}/publish"), None, Some(&admin), &[("if-match", &tag)])
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.body["errors"]["content"].is_array());
    // Unknown post, and a body on a body-less action is simply not read.
    assert_eq!(
        app.send(Method::POST, &format!("{POSTS}/9999/publish"), None, Some(&admin), &[("if-match", &tag)])
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn publishing_is_only_possible_through_the_action() {
    let app = TestApp::new().await;
    let s = app.login().await;
    // `published` is not part of any write DTO.
    let r = app.post(POSTS, json!({"title": "t", "content": "c", "published": true}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(r.body["errors"]["published"][0], "Unknown or read-only field.");
    let id = create(&app, &s, "t").await;
    let item = format!("{POSTS}/{id}");
    for (m, body) in [
        (Method::PATCH, json!({"published": true})),
        (Method::PATCH, json!({"id": 777})),
        (Method::PUT, json!({"title": "t", "content": "c", "published": true})),
    ] {
        let r = write(&app, m.clone(), &item, Some(body.clone()), &s).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{m} {body}");
    }
    let r = app.get(&item, Some(&s)).await;
    assert_eq!((r.body["published"].as_bool(), r.body["id"].as_i64()), (Some(false), Some(id)));
}

#[tokio::test]
async fn patch_semantics_and_validation() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let id = create(&app, &s, "orig").await;
    let item = format!("{POSTS}/{id}");

    let r = write(&app, Method::PATCH, &item, Some(json!({})), &s).await;
    assert_eq!(
        (r.status, r.body["title"].as_str(), r.body["content"].as_str()),
        (StatusCode::OK, Some("orig"), Some("c"))
    );
    let r = write(&app, Method::PATCH, &item, Some(json!({"title": "new"})), &s).await;
    assert_eq!(
        (r.body["title"].as_str(), r.body["content"].as_str()),
        (Some("new"), Some("c")),
        "missing means untouched"
    );
    let r = write(&app, Method::PATCH, &item, Some(json!({"content": ""})), &s).await;
    assert_eq!(
        (r.status, r.body["content"].as_str()),
        (StatusCode::OK, Some("")),
        "empty string is a value, not absence"
    );
    for (body, field) in [
        (json!({"title": null}), "title"),
        (json!({"content": null}), "content"),
        (json!({"title": ""}), "title"),
        (json!({"title": "x".repeat(201)}), "title"),
    ] {
        let r = write(&app, Method::PATCH, &item, Some(body.clone()), &s).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(r.body["errors"][field].is_array(), "{body}: {:?}", r.body);
    }
    // PUT requires every writable field.
    let r = write(&app, Method::PUT, &item, Some(json!({"title": "only title"})), &s).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(r.body["errors"]["content"][0], "This field is required.");
    assert_eq!(app.get(&item, Some(&s)).await.body["title"], "new", "failed requests changed nothing");
    // Unicode survives; NUL does not get in.
    let r = write(&app, Method::PATCH, &item, Some(json!({"title": "Привет 🌍 \u{1F600}"})), &s).await;
    assert_eq!(r.body["title"], "Привет 🌍 \u{1F600}");
    let r = write(&app, Method::PATCH, &item, Some(json!({"title": "a\u{0}b"})), &s).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn hostile_input() {
    let app = TestApp::new().await;
    let s = app.login().await;
    for t in ["'; DROP TABLE blog_posts; --", "<script>alert(1)</script>", "\\' OR 1=1 --", "%s%n%x"] {
        let r = app.post(POSTS, json!({"title": t, "content": t}), Some(&s)).await;
        assert_eq!(r.status, StatusCode::CREATED, "{t}");
        assert_eq!(r.body["title"], t, "stored and returned verbatim, as data");
    }
    assert_eq!(blog::post::Entity::find().count(&app.db).await.unwrap(), 4);
    for q in [
        "search=%27%3B%20DROP%20TABLE%20blog_posts%3B--",
        "ordering=id%3BDROP",
        "published=1%20OR%201%3D1",
        "page=1;DROP",
        "title=x",
    ] {
        let r = app.get(&format!("{POSTS}?{q}"), Some(&s)).await;
        assert!(matches!(r.status, StatusCode::OK | StatusCode::BAD_REQUEST), "{q}: {}", r.status);
    }
    assert_eq!(app.get(&format!("{POSTS}?search=DROP"), Some(&s)).await.body["count"], 1);
    for id in ["1%20OR%201=1", "1;DROP", "-1", "abc", "9999999999999999999999"] {
        assert_eq!(app.get(&format!("{POSTS}/{id}"), Some(&s)).await.status, StatusCode::NOT_FOUND, "{id}");
    }
    // Oversized and malformed bodies.
    let big = "x".repeat(2 * 1024 * 1024);
    let r = app.raw_send(Method::POST, POSTS, &s, &json!({"title": "t", "content": big}).to_string()).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(app.raw_send(Method::POST, POSTS, &s, "{\"title\": ").await.status, StatusCode::BAD_REQUEST);
    assert_eq!(app.raw_send(Method::POST, POSTS, &s, "[]").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(blog::post::Entity::find().count(&app.db).await.unwrap(), 4);
    // Internal details never reach the client.
    app.db.execute_unprepared("ALTER TABLE blog_posts RENAME TO blog_posts_moved").await.unwrap();
    let r = app.get(POSTS, Some(&s)).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    let text = r.body.to_string().to_lowercase();
    assert!(
        !text.contains("blog_posts") && !text.contains("sqlite") && !text.contains("no such table"),
        "{text}"
    );
}

#[tokio::test]
async fn filtering_ordering_and_pagination_over_http() {
    let app = TestApp::new().await;
    let s = app.login().await;
    for i in 0..30 {
        let id = create(&app, &s, &format!("post {i:02}")).await;
        if i % 3 == 0 {
            publish(&app, id, &s).await;
        }
    }
    assert_eq!(app.get(&format!("{POSTS}?published=true"), Some(&s)).await.body["count"], 10);
    assert_eq!(app.get(&format!("{POSTS}?search=post%2005"), Some(&s)).await.body["count"], 1);
    let r = app.get(&format!("{POSTS}?page_size=7&page=5&ordering=title"), Some(&s)).await;
    assert_eq!(r.body["results"].as_array().unwrap().len(), 2);
    assert_eq!(r.body["results"][0]["title"], "post 28");
    assert_eq!(r.body["total_pages"], 5);
    let first = app.get(&format!("{POSTS}?published=true&ordering=title&page_size=3"), Some(&s)).await;
    assert_eq!(first.body["count"], 10);
    assert_eq!(first.body["next"], format!("{POSTS}?published=true&ordering=title&page_size=3&page=2"));
    let second = app.get(first.body["next"].as_str().unwrap(), Some(&s)).await;
    assert_eq!(second.body["previous"], format!("{POSTS}?published=true&ordering=title&page_size=3&page=1"));
    assert_eq!(second.body["count"], 10);
    for bad in [
        "page_size=1000",
        "page=0",
        "ordering=content",
        "ordering=nope",
        "content=x",
        "published=maybe",
        "id=1",
    ] {
        assert_eq!(
            app.get(&format!("{POSTS}?{bad}"), Some(&s)).await.status,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
}

#[tokio::test]
async fn function_based_view_and_nested_router() {
    let app = TestApp::new().await;
    assert_eq!(app.get("/api/v1/blog/summary", None).await.status, StatusCode::UNAUTHORIZED);
    let s = app.login().await;
    let id = create(&app, &s, "a").await;
    create(&app, &s, "b").await;
    publish(&app, id, &s).await;
    let r = app.get("/api/v1/blog/summary", Some(&s)).await;
    assert_eq!(
        (r.status, r.body["total"].as_u64(), r.body["published"].as_u64()),
        (StatusCode::OK, Some(2), Some(1))
    );
}

#[tokio::test]
async fn existing_public_endpoint_and_admin_still_work() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let id = create(&app, &s, "visible").await;
    publish(&app, id, &s).await;
    let r = app.get("/api/posts", None).await;
    assert_eq!((r.status, r.body[0]["title"].as_str()), (StatusCode::OK, Some("visible")));
    assert_eq!(app.get("/admin/api/models", Some(&s)).await.status, StatusCode::OK);
}

#[test]
fn docs_policy_from_configuration() {
    use caravel_rest::DocsAccess;
    let docs = |vars: &[(&str, &str)]| {
        let settings = blog::settings::BlogSettings::loader().environment(vars.iter().copied()).load();
        settings.map(|s: blog::settings::BlogSettings| s.api_docs.config())
    };
    assert!(!docs(&[("BLOG_API_DOCS", "off")]).unwrap().enabled);
    assert_eq!(docs(&[]).unwrap().access, DocsAccess::Authenticated, "closed by default");
    for (text, access) in [
        ("public", DocsAccess::Public),
        ("authenticated", DocsAccess::Authenticated),
        ("admin", DocsAccess::Admin),
    ] {
        assert_eq!(docs(&[("BLOG_API_DOCS", text), ("BLOG_BIN", "/x")]).unwrap().access, access);
    }
    for bad in ["bogus", "Public", ""] {
        assert!(docs(&[("BLOG_API_DOCS", bad)]).is_err(), "{bad:?} is not taken for a default");
    }
}

#[tokio::test]
async fn query_count_is_constant_no_n_plus_one() {
    let (app, log) = TestApp::with_query_log().await;
    let s = app.login().await;
    for i in 0..30 {
        let id = create(&app, &s, &format!("post {i}")).await;
        if i % 2 == 0 {
            publish(&app, id, &s).await;
        }
    }
    let queries = |uri: &'static str, session: Option<&Session>| {
        let (app, log) = (&app, &log);
        let session = session.cloned();
        async move {
            log.lock().unwrap().clear();
            let r = app.get(uri, session.as_ref()).await;
            assert_eq!(r.status, StatusCode::OK, "{uri}");
            let n = log.lock().unwrap().len();
            let sql = log.lock().unwrap().join("\n");
            (n, sql)
        }
    };
    // Anonymous list, cold count cache: one COUNT and one SELECT.
    let (small, _) = queries("/api/v1/posts?page_size=1", None).await;
    assert_eq!(small, 2, "a cold list pays for COUNT and SELECT");
    // Warm count cache: the total is served from cache — a repeat list is one
    // SELECT, and the page size must not change that (no N+1).
    let (big, sql) = queries("/api/v1/posts?page_size=25", None).await;
    println!("QUERIES caravel GET /api/v1/posts (anonymous) = {big}");
    assert_eq!(big, 1, "the count cache removes the per-request COUNT:\n{sql}");
    // A write invalidates the cached total: the next list pays for the COUNT again.
    let r = app.post("/api/v1/posts", json!({"title": "fresh", "content": "c"}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let (after, sql) = queries("/api/v1/posts?page_size=25", None).await;
    assert_eq!(after, 2, "a write invalidates the cached total:\n{sql}");
    // Authenticated: the shared session check adds a fixed number of statements,
    // independent of page size. The first list for this identity is cold (COUNT +
    // SELECT); a repeat is warm (SELECT only).
    let (a_small, _) = queries("/api/v1/posts?page_size=1", Some(&s)).await;
    let (a_big, sql) = queries("/api/v1/posts?page_size=100", Some(&s)).await;
    assert_eq!(a_small, a_big + 1, "the cold authenticated list pays for the COUNT:\n{sql}");
    assert!(a_big <= 5, "session + user + grants + groups + select: {sql}");
    // One object: authentication + a single SELECT.
    let (one_anon, _) = queries("/api/v1/posts/1", None).await;
    assert_eq!(one_anon, 1);
}

#[tokio::test]
async fn options_and_refused_accept_headers_cost_no_query_and_reveal_no_draft() {
    let (app, log) = TestApp::with_query_log().await;
    let s = app.login().await;
    let id = create(&app, &s, "draft").await;
    let draft = format!("{POSTS}/{id}");
    assert_eq!(app.get(&draft, None).await.status, StatusCode::NOT_FOUND, "drafts are hidden");

    // Hidden, existing and missing ids, with good, bad and no credentials: one answer.
    log.lock().unwrap().clear();
    for uri in [draft.as_str(), "/api/v1/posts/999999", "/api/v1/posts/not-an-id"] {
        for auth in [None, Some("Bearer cv_forged"), Some("Basic eDp5")] {
            let extra: Vec<_> = auth.iter().map(|a| ("authorization", *a)).collect();
            let r = app.send(Method::OPTIONS, uri, None, None, &extra).await;
            assert_eq!(r.status, StatusCode::NO_CONTENT, "{uri} {auth:?}");
            assert_eq!(r.headers[header::ALLOW], "GET, HEAD, PUT, PATCH, DELETE, OPTIONS");
        }
        let r = app.send(Method::GET, uri, None, None, &[("accept", "text/html")]).await;
        assert_eq!(r.status, StatusCode::NOT_ACCEPTABLE, "{uri}");
    }
    let r = app.send(Method::POST, POSTS, Some(valid()), Some(&s), &[("accept", "application/xml")]).await;
    assert_eq!(r.status, StatusCode::NOT_ACCEPTABLE);
    let sql = log.lock().unwrap().join("\n");
    assert!(sql.is_empty(), "no statement may run for these requests:\n{sql}");
    assert_eq!(blog::post::Entity::find().count(&app.db).await.unwrap(), 1, "the refused POST wrote nothing");

    // HEAD follows GET's visibility rules.
    assert_eq!(app.send(Method::HEAD, &draft, None, None, &[]).await.status, StatusCode::NOT_FOUND);
    let head = app.send(Method::HEAD, &draft, None, Some(&s), &[]).await;
    assert_eq!((head.status, head.body.as_str()), (StatusCode::OK, Some("")));
    assert_eq!(head.headers[header::ETAG], app.etag(&draft, &s).await);

    // A function-based view documents 406 too, and the admin API is not affected.
    let r = app.send(Method::GET, "/api/v1/blog/summary", None, Some(&s), &[("accept", "text/csv")]).await;
    assert_eq!(r.status, StatusCode::NOT_ACCEPTABLE);
    let r = app.send(Method::GET, ADMIN_POSTS, None, Some(&s), &[("accept", "text/html")]).await;
    assert_eq!(r.status, StatusCode::OK);
}
