//! Per-model permissions, superuser rules and the audit log.

mod common;

use axum::http::{Method, StatusCode};
use caravel_admin::groups::{self, GroupError};
use caravel_admin::permissions::{self, Action};
use common::{PASSWORD, TestApp, posts};
use sea_orm::ActiveValue::Set;
use serde_json::{Value, json};

const POSTS: &str = "/admin/api/models/posts/records";
const NEW: fn() -> Value = || json!({"title": "t", "content": "c", "published": true});

/// One published post, "t" / "c"; returns its URL.
async fn seeded(app: &TestApp) -> String {
    let published = |p: &mut blog::post::ActiveModel| {
        (p.title, p.published) = (Set("t".into()), Set(true));
    };
    let post = posts().create_with(&app.db, published).await.unwrap();
    format!("{POSTS}/{}", post.id)
}

#[tokio::test]
async fn new_users_can_do_nothing_and_cannot_even_see_models_exist() {
    let app = TestApp::new().await;
    let item = seeded(&app).await;
    let u = app.restricted_session("nobody").await;

    let r = app.get("/admin/api/models", Some(&u)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["models"], json!([]));
    assert_eq!(r.body["permissions"]["is_superuser"], false);
    assert_eq!(r.body["permissions"]["models"]["posts"], json!([]));

    // 404 (not 403) so the model's existence is not revealed, for every operation.
    for (m, uri, body) in [
        (Method::GET, "/admin/api/models/posts".to_owned(), None),
        (Method::GET, POSTS.to_owned(), None),
        (Method::POST, POSTS.to_owned(), Some(NEW())),
        (Method::GET, item.clone(), None),
        (Method::PATCH, item.clone(), Some(json!({"title": "x"}))),
        (Method::DELETE, item.clone(), None),
        (Method::PATCH, format!("{POSTS}/bulk"), Some(json!({"items": [], "changes": {"title": "x"}}))),
        (Method::DELETE, format!("{POSTS}/bulk"), Some(json!({"items": []}))),
    ] {
        let r = app.send(m.clone(), &uri, body, Some(&u), &[("if-match", "\"00\"")]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{m} {uri}");
    }
}

#[tokio::test]
async fn view_only_user_can_read_but_every_write_is_forbidden() {
    let app = TestApp::new().await;
    let item = seeded(&app).await;
    let u = app.restricted_session("viewer").await;
    permissions::grant(&app.db, "viewer", "posts", &[Action::View]).await.unwrap();

    assert_eq!(app.get("/admin/api/models", Some(&u)).await.body["models"][0]["slug"], "posts");
    assert_eq!(app.get(POSTS, Some(&u)).await.body["total"], 1);
    let tag = app.etag(&item, &u).await;

    assert_eq!(app.post(POSTS, NEW(), Some(&u)).await.status, StatusCode::FORBIDDEN);
    let r =
        app.send(Method::PATCH, &item, Some(json!({"title": "x"})), Some(&u), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = app.send(Method::PUT, &item, Some(NEW()), Some(&u), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = app.send(Method::DELETE, &item, None, Some(&u), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let target = json!({"id": item.rsplit('/').next().unwrap(), "etag": tag});
    let r = app
        .send(
            Method::PATCH,
            &format!("{POSTS}/bulk"),
            Some(json!({"items": [target.clone()], "changes": {"title": "x"}})),
            Some(&u),
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = app
        .send(Method::DELETE, &format!("{POSTS}/bulk"), Some(json!({"items": [target]})), Some(&u), &[])
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // Nothing was changed.
    let admin = app.login().await;
    assert_eq!(app.get(&item, Some(&admin)).await.body["title"], "t");
}

#[tokio::test]
async fn export_requires_the_view_grant() {
    let app = TestApp::new().await;
    let _item = seeded(&app).await;

    // View-only: can export, and the export is subject to the same allowlists as listing.
    let viewer = app.restricted_session("viewer").await;
    permissions::grant(&app.db, "viewer", "posts", &[Action::View]).await.unwrap();
    let r = app.get("/admin/api/models/posts/export", Some(&viewer)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body.as_str().unwrap(), "id,title,content,published,cover,attachment\r\n1,t,c,true,,\r\n");
    assert_eq!(
        app.get("/admin/api/models/posts/export?filter.title=x", Some(&viewer)).await.status,
        StatusCode::BAD_REQUEST
    );

    // No View grant (add-only, or nothing at all): the model is invisible, so
    // export answers 404 just like listing does. 403 is unreachable for export:
    // the guard's action is View itself, the same grant that hides the model.
    for name in ["adder", "nobody"] {
        let u = app.restricted_session(name).await;
        if name == "adder" {
            permissions::grant(&app.db, "adder", "posts", &[Action::Add]).await.unwrap();
        }
        assert_eq!(
            app.get("/admin/api/models/posts/export", Some(&u)).await.status,
            StatusCode::NOT_FOUND,
            "{name}"
        );
    }

    // Unknown slugs are 404 for any authenticated caller.
    assert_eq!(
        app.get("/admin/api/models/nope/export", Some(&app.login().await)).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn each_action_is_independent() {
    let app = TestApp::new().await;
    let item = seeded(&app).await;

    // add only
    let u = app.restricted_session("adder").await;
    permissions::grant(&app.db, "adder", "posts", &[Action::Add]).await.unwrap();
    assert_eq!(app.post(POSTS, NEW(), Some(&u)).await.status, StatusCode::CREATED);
    assert_eq!(app.get(POSTS, Some(&u)).await.status, StatusCode::NOT_FOUND, "add does not imply view");

    // change only
    let u = app.restricted_session("changer").await;
    permissions::grant(&app.db, "changer", "posts", &[Action::Change]).await.unwrap();
    let admin = app.login().await;
    let tag = app.etag(&item, &admin).await;
    let r = app
        .send(Method::PATCH, &item, Some(json!({"title": "edited"})), Some(&u), &[("if-match", &tag)])
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(app.post(POSTS, NEW(), Some(&u)).await.status, StatusCode::NOT_FOUND);

    // delete only
    let u = app.restricted_session("deleter").await;
    permissions::grant(&app.db, "deleter", "posts", &[Action::Delete]).await.unwrap();
    let tag = app.etag(&item, &admin).await;
    let r =
        app.send(Method::PATCH, &item, Some(json!({"title": "no"})), Some(&u), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = app.send(Method::DELETE, &item, None, Some(&u), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn grants_and_revocations_apply_to_live_sessions_immediately() {
    let app = TestApp::new().await;
    seeded(&app).await;
    let u = app.restricted_session("live").await;
    assert_eq!(app.get(POSTS, Some(&u)).await.status, StatusCode::NOT_FOUND);

    let added = permissions::grant(&app.db, "live", "posts", &[Action::View, Action::Add]).await.unwrap();
    assert_eq!(added.len(), 2);
    assert_eq!(
        permissions::grant(&app.db, "live", "posts", &[Action::View]).await.unwrap().len(),
        0,
        "idempotent"
    );
    assert_eq!(app.get(POSTS, Some(&u)).await.status, StatusCode::OK);
    let s = app.get("/admin/api/session", Some(&u)).await;
    assert_eq!(s.body["permissions"]["models"]["posts"], json!(["view", "add"]));

    assert_eq!(permissions::revoke(&app.db, "live", "posts", &[Action::View]).await.unwrap(), 1);
    assert_eq!(app.get(POSTS, Some(&u)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(app.post(POSTS, NEW(), Some(&u)).await.status, StatusCode::CREATED, "add remained");
}

#[tokio::test]
async fn grant_validation() {
    let app = TestApp::new().await;
    assert!(matches!(
        permissions::grant(&app.db, "ghost", "posts", &[Action::View]).await,
        Err(permissions::PermissionError::NoSuchUser(_))
    ));
    app.restricted_session("u").await;
    for bad in ["", "Bad Slug", "posts'; DROP TABLE admin_users;--"] {
        assert!(matches!(
            permissions::grant(&app.db, "u", bad, &[Action::View]).await,
            Err(permissions::PermissionError::BadSlug)
        ));
    }
}

#[tokio::test]
async fn only_superusers_read_the_audit_log() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    assert_eq!(app.get("/admin/api/audit", Some(&admin)).await.status, StatusCode::OK);

    let u = app.restricted_session("plain").await;
    permissions::grant(
        &app.db,
        "plain",
        "posts",
        &[Action::View, Action::Add, Action::Change, Action::Delete],
    )
    .await
    .unwrap();
    let r = app.get("/admin/api/audit", Some(&u)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "even full model rights do not include the audit log");
    assert_eq!(app.get("/admin/api/audit", None).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.get("/admin/api/session", Some(&admin)).await.body["permissions"]["is_superuser"], true);
}

#[tokio::test]
async fn audit_log_records_who_did_what_without_secrets() {
    let app = TestApp::new().await;
    let s = app.login().await;
    app.login_as("admin", "wrong wrong wrong", "10.7.0.1:1").await;

    let r = app
        .post(POSTS, json!({"title": "first", "content": "x".repeat(3000), "published": false}), Some(&s))
        .await;
    let item = format!("{POSTS}/{}", r.body["id"]);
    app.write_fresh(Method::PATCH, &item, Some(json!({"title": "second", "published": true})), &s).await;
    app.write_fresh(Method::DELETE, &item, None, &s).await;
    app.send(Method::POST, "/admin/api/logout", None, Some(&s), &[]).await;

    let s2 = app.login().await;
    let log = app.get("/admin/api/audit?per_page=100", Some(&s2)).await.body;
    let events: Vec<(&str, &str)> = log["results"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .map(|e| (e["event"].as_str().unwrap(), e["username"].as_str().unwrap()))
        .collect();
    assert_eq!(
        events,
        [
            ("login", "admin"),
            ("login_failed", "admin"),
            ("create", "admin"),
            ("update", "admin"),
            ("delete", "admin"),
            ("logout", "admin"),
            ("login", "admin"),
        ]
    );

    let by = |ev: &str| log["results"].as_array().unwrap().iter().find(|e| e["event"] == ev).unwrap().clone();
    let (create, update, delete) = (by("create"), by("update"), by("delete"));
    assert_eq!((create["model"].as_str(), create["record_id"].as_i64()), (Some("posts"), Some(1)));
    assert_eq!(update["detail"]["changes"]["title"], json!({"from": "first", "to": "second"}));
    assert_eq!(update["detail"]["changes"]["published"], json!({"from": false, "to": true}));
    assert!(update["detail"]["changes"].get("content").is_none(), "unchanged fields are not logged");
    assert_eq!(delete["detail"]["before"]["title"], "second");
    // Long values are clipped rather than bloating the log.
    let logged = create["detail"]["after"]["content"].as_str().unwrap();
    assert!(logged.chars().count() < 1100 && logged.contains("truncated"), "{}", logged.len());

    // No secrets anywhere in the log.
    let dump = log.to_string();
    for secret in [PASSWORD, "wrong wrong wrong", &s.csrf, s.cookie.split_once('=').unwrap().1] {
        assert!(!dump.contains(secret), "audit log leaked {secret:?}");
    }
}

#[tokio::test]
async fn audit_log_paginates_newest_first_and_rejects_other_parameters() {
    let app = TestApp::new().await;
    let s = app.login().await;
    for i in 0..5 {
        app.post(POSTS, json!({"title": format!("p{i}"), "content": "c", "published": true}), Some(&s)).await;
    }
    let r = app.get("/admin/api/audit?per_page=2&page=1", Some(&s)).await.body;
    assert_eq!(r["total"], 6, "login + 5 creates");
    assert_eq!(r["results"].as_array().unwrap().len(), 2);
    assert_eq!(r["results"][0]["detail"]["after"]["title"], "p4");
    for bad in ["sort=id", "q=x", "filter.event=login", "per_page=0", "per_page=101", "page=0"] {
        assert_eq!(
            app.get(&format!("/admin/api/audit?{bad}"), Some(&s)).await.status,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
}

// ----- groups (ADR-0020) -----

fn slug_action_via(rows: &[(String, Action, Option<String>)]) -> Vec<(&str, &str, Option<&str>)> {
    rows.iter().map(|(s, a, v)| (s.as_str(), a.as_str(), v.as_deref())).collect()
}

#[tokio::test]
async fn group_grants_merge_with_direct_grants_and_revoke_immediately() {
    let app = TestApp::new().await;
    seeded(&app).await;
    let u = app.restricted_session("carol").await;
    assert_eq!(app.get(POSTS, Some(&u)).await.status, StatusCode::NOT_FOUND);

    groups::create_group(&app.db, "editors").await.unwrap();
    let added = groups::grant(&app.db, "editors", "posts", &[Action::View, Action::Change]).await.unwrap();
    assert_eq!(added.len(), 2);
    assert_eq!(
        groups::grant(&app.db, "editors", "posts", &[Action::View]).await.unwrap().len(),
        0,
        "idempotent"
    );

    // A group's grants mean nothing until the user joins it.
    assert_eq!(app.get(POSTS, Some(&u)).await.status, StatusCode::NOT_FOUND);
    assert!(groups::add_member(&app.db, "carol", "editors").await.unwrap());
    assert!(!groups::add_member(&app.db, "carol", "editors").await.unwrap(), "idempotent");

    // The group grant takes effect on the member's very next request.
    assert_eq!(app.get(POSTS, Some(&u)).await.status, StatusCode::OK);
    let s = app.get("/admin/api/session", Some(&u)).await;
    let mut actions: Vec<_> = s.body["permissions"]["models"]["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_owned())
        .collect();
    actions.sort();
    assert_eq!(actions, ["change", "view"]);

    // Provenance: group grants show their source group; a direct grant wins.
    permissions::grant(&app.db, "carol", "posts", &[Action::Delete]).await.unwrap();
    permissions::grant(&app.db, "carol", "notes", &[Action::View]).await.unwrap();
    let (_, rows) = permissions::describe(&app.db, "carol").await.unwrap();
    let mut want = slug_action_via(&rows);
    want.sort();
    assert_eq!(
        want,
        [
            ("notes", "view", None),
            ("posts", "change", Some("editors")),
            ("posts", "delete", None),
            ("posts", "view", Some("editors"))
        ]
    );

    // Revoking from the group takes effect immediately; the direct grant stays.
    assert_eq!(
        groups::revoke(&app.db, "editors", "posts", &[Action::View, Action::Change]).await.unwrap(),
        2
    );
    assert_eq!(groups::revoke(&app.db, "editors", "posts", &[Action::View]).await.unwrap(), 0, "idempotent");
    // Without `view` the model is invisible again — even though `delete` remains.
    assert_eq!(app.get(POSTS, Some(&u)).await.status, StatusCode::NOT_FOUND);
    let (_, rows) = permissions::describe(&app.db, "carol").await.unwrap();
    assert_eq!(slug_action_via(&rows), [("notes", "view", None), ("posts", "delete", None)]);

    // Leaving the group is equally immediate.
    assert_eq!(groups::remove_member(&app.db, "carol", "editors").await.unwrap(), 1);
    assert_eq!(groups::remove_member(&app.db, "carol", "editors").await.unwrap(), 0, "idempotent");
    assert_eq!(app.get(POSTS, Some(&u)).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn deletegroup_removes_memberships_and_grants_without_cascades() {
    let app = TestApp::new().await;
    let u = app.restricted_session("carol").await;
    groups::create_group(&app.db, "readers").await.unwrap();
    groups::create_group(&app.db, "writers").await.unwrap();
    groups::grant(&app.db, "readers", "posts", &[Action::View]).await.unwrap();
    groups::grant(&app.db, "writers", "posts", &[Action::Change]).await.unwrap();
    groups::add_member(&app.db, "carol", "readers").await.unwrap();
    groups::add_member(&app.db, "carol", "writers").await.unwrap();
    assert_eq!(app.get(POSTS, Some(&u)).await.status, StatusCode::OK);

    // Deleting one group leaves the other intact: carol keeps `change` but loses `view`.
    groups::delete_group(&app.db, "readers").await.unwrap();
    let (_, rows) = permissions::describe(&app.db, "carol").await.unwrap();
    assert_eq!(slug_action_via(&rows), [("posts", "change", Some("writers"))]);
    // The deleted group is gone: re-joining fails, and so does deleting it again.
    assert!(matches!(groups::add_member(&app.db, "carol", "readers").await, Err(GroupError::NoSuchGroup(_))));
    assert!(matches!(groups::delete_group(&app.db, "readers").await, Err(GroupError::NoSuchGroup(_))));
    assert!(matches!(
        groups::grant(&app.db, "readers", "posts", &[Action::View]).await,
        Err(GroupError::NoSuchGroup(_))
    ));

    // Deleting the last group leaves the member with no group-derived grants.
    groups::delete_group(&app.db, "writers").await.unwrap();
    let (_, rows) = permissions::describe(&app.db, "carol").await.unwrap();
    assert!(rows.is_empty());
    assert_eq!(app.get(POSTS, Some(&u)).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn groups_cannot_grant_unknown_actions_or_bypass_the_slug_rule() {
    let app = TestApp::new().await;
    // Hostile group names follow the model-slug rule.
    for bad in ["", "Bad Name", "ed itors", "éditors", &"x".repeat(101), "posts'; DROP TABLE admin_users;--"]
    {
        assert!(matches!(groups::create_group(&app.db, bad).await, Err(GroupError::BadName)), "{bad:?}");
    }
    groups::create_group(&app.db, "ok-group_1").await.unwrap();
    assert!(matches!(groups::create_group(&app.db, "ok-group_1").await, Err(GroupError::Duplicate(_))));

    // Unknown users and groups are rejected, not silently stored.
    assert!(matches!(
        groups::grant(&app.db, "ghost", "posts", &[Action::View]).await,
        Err(GroupError::NoSuchGroup(_))
    ));
    assert!(matches!(
        groups::add_member(&app.db, "ghost", "ok-group_1").await,
        Err(GroupError::NoSuchUser(_))
    ));
    assert!(matches!(
        groups::add_member(&app.db, "carol-unknown", "ok-group_1").await,
        Err(GroupError::NoSuchUser(_))
    ));
    assert!(matches!(
        groups::remove_member(&app.db, "carol-unknown", "ok-group_1").await,
        Err(GroupError::NoSuchUser(_))
    ));
    // A grant on a malformed model slug is rejected even for a real group.
    assert!(matches!(
        groups::grant(&app.db, "ok-group_1", "Bad Slug", &[Action::View]).await,
        Err(GroupError::BadName)
    ));
}

#[tokio::test]
async fn two_groups_union_and_membership_loss_is_immediate() {
    let app = TestApp::new().await;
    let u = app.restricted_session("carol").await;
    groups::create_group(&app.db, "readers").await.unwrap();
    groups::create_group(&app.db, "writers").await.unwrap();
    groups::grant(&app.db, "readers", "posts", &[Action::View]).await.unwrap();
    groups::grant(&app.db, "writers", "posts", &[Action::Change]).await.unwrap();
    // Both groups grant `view` on posts: the same pair lists both sources.
    groups::grant(&app.db, "writers", "posts", &[Action::View]).await.unwrap();
    groups::add_member(&app.db, "carol", "readers").await.unwrap();
    groups::add_member(&app.db, "carol", "writers").await.unwrap();

    let (_, rows) = permissions::describe(&app.db, "carol").await.unwrap();
    assert_eq!(
        slug_action_via(&rows),
        [("posts", "view", Some("readers, writers")), ("posts", "change", Some("writers"))]
    );

    // Losing one membership removes only that group's exclusive grants.
    groups::remove_member(&app.db, "carol", "readers").await.unwrap();
    let (_, rows) = permissions::describe(&app.db, "carol").await.unwrap();
    assert_eq!(
        slug_action_via(&rows),
        [("posts", "view", Some("writers")), ("posts", "change", Some("writers"))]
    );
    assert_eq!(app.get(POSTS, Some(&u)).await.status, StatusCode::OK);
}
