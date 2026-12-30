//! Optimistic concurrency: ETag on reads, mandatory `If-Match` on writes.

mod common;

use axum::http::{Method, StatusCode, header};
use common::{Session, TestApp};
use serde_json::json;

const POSTS: &str = "/admin/api/models/posts/records";

async fn make(app: &TestApp, s: &Session, title: &str) -> (String, String) {
    let r = app.post(POSTS, json!({"title": title, "content": "c", "published": false}), Some(s)).await;
    assert_eq!(r.status, StatusCode::CREATED);
    let id = r.body["id"].as_i64().unwrap();
    (format!("{POSTS}/{id}"), r.headers[header::ETAG].to_str().unwrap().to_owned())
}

#[tokio::test]
async fn reads_and_writes_carry_etags_that_track_changes() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let (uri, created_tag) = make(&app, &s, "one").await;
    assert!(
        created_tag.starts_with('"') && created_tag.ends_with('"') && created_tag.len() == 34,
        "{created_tag}"
    );
    assert_eq!(app.etag(&uri, &s).await, created_tag, "GET agrees with the create response");
    assert_eq!(app.etag(&uri, &s).await, created_tag, "stable while unchanged");
    let cached = app.send(Method::GET, &uri, None, Some(&s), &[("if-none-match", &created_tag)]).await;
    assert_eq!(cached.status, StatusCode::NOT_MODIFIED);
    assert_eq!(cached.headers[header::ETAG], created_tag);

    let r = app
        .send(Method::PATCH, &uri, Some(json!({"title": "two"})), Some(&s), &[("if-match", &created_tag)])
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let new_tag = r.headers[header::ETAG].to_str().unwrap().to_owned();
    assert_ne!(new_tag, created_tag);
    assert_eq!(app.etag(&uri, &s).await, new_tag);
}

#[tokio::test]
async fn writes_without_a_valid_precondition_are_refused() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let (uri, tag) = make(&app, &s, "p").await;
    let body = json!({"title": "x", "content": "c", "published": true});

    for m in [Method::PUT, Method::PATCH, Method::DELETE] {
        let b = (m != Method::DELETE).then(|| body.clone());
        let r = app.send(m.clone(), &uri, b.clone(), Some(&s), &[]).await;
        assert_eq!(r.status, StatusCode::PRECONDITION_REQUIRED, "{m} without If-Match");
        assert_eq!(r.body["error"]["code"], "precondition_required");
        for bad in ["*", "abc", "\"zz\"", "\"\"", &format!("{tag}, {tag}")] {
            let r = app.send(m.clone(), &uri, b.clone(), Some(&s), &[("if-match", bad)]).await;
            assert_eq!(r.status, StatusCode::BAD_REQUEST, "{m} If-Match {bad:?}");
        }
    }
    // Nothing changed.
    assert_eq!(app.get(&uri, Some(&s)).await.body["title"], "p");
}

#[tokio::test]
async fn stale_etag_is_rejected_and_nothing_is_written() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let (uri, tag) = make(&app, &s, "orig").await;

    // Someone else edits first.
    let r = app
        .send(Method::PATCH, &uri, Some(json!({"title": "theirs"})), Some(&s), &[("if-match", &tag)])
        .await;
    assert_eq!(r.status, StatusCode::OK);

    // Our write, based on the old read, must not clobber it.
    let r =
        app.send(Method::PATCH, &uri, Some(json!({"title": "mine"})), Some(&s), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(r.body["error"]["code"], "precondition_failed");
    let r = app.send(Method::DELETE, &uri, None, Some(&s), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(app.get(&uri, Some(&s)).await.body["title"], "theirs");

    // Re-read, then the same edit goes through.
    let r = app.write_fresh(Method::PATCH, &uri, Some(json!({"title": "mine"})), &s).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["title"], "mine");
}

#[tokio::test]
async fn precondition_failure_beats_validation_but_not_authorization() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let (uri, _) = make(&app, &s, "v").await;
    let stale = "\"00000000000000000000000000000000\"";
    // Invalid payload + stale tag: we report the conflict, and never write.
    let r = app.send(Method::PATCH, &uri, Some(json!({"title": ""})), Some(&s), &[("if-match", stale)]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED);
    // A missing record is 404 regardless of the tag.
    let r = app
        .send(
            Method::PATCH,
            &format!("{POSTS}/9999"),
            Some(json!({"title": "x"})),
            Some(&s),
            &[("if-match", stale)],
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn concurrent_requests_with_one_etag_yield_exactly_one_success() {
    let app = TestApp::new().await;
    let s = app.login().await;
    for round in 0..5 {
        let (uri, tag) = make(&app, &s, &format!("race{round}")).await;
        let attempt = |i: usize| {
            let (app, s, uri, tag) = (&app, &s, uri.clone(), tag.clone());
            async move {
                app.send(
                    Method::PATCH,
                    &uri,
                    Some(json!({"content": format!("writer {i}")})),
                    Some(s),
                    &[("if-match", &tag)],
                )
                .await
                .status
            }
        };
        let results = tokio::join!(attempt(0), attempt(1), attempt(2), attempt(3), attempt(4), attempt(5));
        let all = [results.0, results.1, results.2, results.3, results.4, results.5];
        let wins = all.iter().filter(|s| **s == StatusCode::OK).count();
        let conflicts = all.iter().filter(|s| **s == StatusCode::PRECONDITION_FAILED).count();
        assert_eq!((wins, conflicts), (1, 5), "round {round}: {all:?}");
    }
}

#[tokio::test]
async fn delete_with_current_etag_works_and_second_delete_is_404() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let (uri, tag) = make(&app, &s, "d").await;
    let r = app.send(Method::DELETE, &uri, None, Some(&s), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = app.send(Method::DELETE, &uri, None, Some(&s), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn admin_bulk_writes_are_atomic_and_conditional_per_record() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let (first_uri, first_tag) = make(&app, &s, "first").await;
    let (second_uri, second_tag) = make(&app, &s, "second").await;
    let first_id = first_uri.rsplit('/').next().unwrap();
    let second_id = second_uri.rsplit('/').next().unwrap();
    let bulk = format!("{POSTS}/bulk");

    let updated = app
        .send(
            Method::PATCH,
            &bulk,
            Some(json!({
                "items": [
                    {"id": first_id.parse::<i64>().unwrap(), "etag": first_tag},
                    {"id": second_id.parse::<i64>().unwrap(), "etag": second_tag},
                ],
                "changes": {"published": true},
            })),
            Some(&s),
            &[],
        )
        .await;
    assert_eq!(updated.status, StatusCode::OK, "{:?}", updated.body);
    assert_eq!(updated.body["updated"], 2);
    assert_eq!(app.get(&first_uri, Some(&s)).await.body["published"], true);
    assert_eq!(app.get(&second_uri, Some(&s)).await.body["published"], true);
    let audit = app.get("/admin/api/audit?per_page=100", Some(&s)).await;
    let bulk_updates = audit.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["event"] == "update" && entry["detail"]["bulk"] == true)
        .count();
    assert_eq!(bulk_updates, 2, "one audit row is written per changed record");

    let first_current = app.etag(&first_uri, &s).await;
    let second_stale = app.etag(&second_uri, &s).await;
    let changed = app
        .send(
            Method::PATCH,
            &second_uri,
            Some(json!({"title": "changed elsewhere"})),
            Some(&s),
            &[("if-match", &second_stale)],
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK);
    let failed = app
        .send(
            Method::PATCH,
            &bulk,
            Some(json!({
                "items": [
                    {"id": first_id, "etag": first_current},
                    {"id": second_id, "etag": second_stale},
                ],
                "changes": {"content": "must roll back"},
            })),
            Some(&s),
            &[],
        )
        .await;
    assert_eq!(failed.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(app.get(&first_uri, Some(&s)).await.body["content"], "c");

    let first_current = app.etag(&first_uri, &s).await;
    let second_current = app.etag(&second_uri, &s).await;
    let deleted = app
        .send(
            Method::DELETE,
            &bulk,
            Some(json!({"items": [
                {"id": first_id, "etag": first_current},
                {"id": second_id, "etag": second_current},
            ]})),
            Some(&s),
            &[],
        )
        .await;
    assert_eq!(deleted.status, StatusCode::OK, "{:?}", deleted.body);
    assert_eq!(deleted.body["deleted"], 2);
    assert_eq!(app.get(POSTS, Some(&s)).await.body["total"], 0);
}

const MATCHING: &str = "/admin/api/models/posts/records/bulk/matching";

#[tokio::test]
async fn a_set_that_changed_since_it_was_counted_is_left_alone() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let (first, _) = make(&app, &s, "first").await;
    let (second, _) = make(&app, &s, "second").await;
    let drafts = format!("{MATCHING}?filter.published=false");

    // Every way the set can change: a member edited, one that no longer matches, one more, one less.
    for (what, method, uri, body) in [
        ("edited", Method::PATCH, first.clone(), Some(json!({"content": "edited"}))),
        ("left", Method::PATCH, first.clone(), Some(json!({"published": true}))),
        ("joined", Method::PATCH, first, Some(json!({"published": false}))),
        ("deleted", Method::DELETE, second, None),
    ] {
        let tag = app.etag(&drafts, &s).await;
        assert!(app.write_fresh(method, &uri, body, &s).await.status.is_success());
        let before = app.get(POSTS, Some(&s)).await.body;
        for (method, body) in
            [(Method::PATCH, Some(json!({"changes": {"title": "bulk"}}))), (Method::DELETE, None)]
        {
            let r = app.send(method.clone(), &drafts, body, Some(&s), &[("if-match", &tag)]).await;
            assert_eq!(r.status, StatusCode::PRECONDITION_FAILED, "{what}: {method}");
        }
        assert_eq!(app.get(POSTS, Some(&s)).await.body, before, "{what}: nothing was written");
    }
    assert_eq!(
        app.get("/admin/api/audit?event=update", Some(&s)).await.body["total"],
        3,
        "only the single edits"
    );

    // A change outside the set is irrelevant to it.
    let tag = app.etag(&drafts, &s).await;
    let r = app.post(POSTS, json!({"title": "x", "content": "c", "published": true}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::CREATED);
    let r = app.send(Method::DELETE, &drafts, None, Some(&s), &[("if-match", &tag)]).await;
    assert_eq!((r.status, &r.body), (StatusCode::OK, &json!({"deleted": 1})));
}

#[tokio::test]
async fn concurrent_bulk_writes_on_one_set_yield_exactly_one_success() {
    let app = TestApp::new().await;
    let s = app.login().await;
    for round in 0..4 {
        for i in 0..5 {
            make(&app, &s, &format!("race {round} {i}")).await;
        }
        let tag = app.etag(MATCHING, &s).await;
        let attempt = |i: usize| {
            let (app, s, tag) = (&app, &s, tag.clone());
            // Odd rounds delete: a loser then finds the records gone rather than changed.
            let (method, body) = if round % 2 == 0 {
                (Method::PATCH, Some(json!({"changes": {"content": format!("writer {round} {i}")}})))
            } else {
                (Method::DELETE, None)
            };
            async move { app.send(method, MATCHING, body, Some(s), &[("if-match", &tag)]).await.status }
        };
        let results = tokio::join!(attempt(0), attempt(1), attempt(2), attempt(3));
        let mut all = [results.0, results.1, results.2, results.3];
        all.sort();
        let lost = StatusCode::PRECONDITION_FAILED;
        assert_eq!(all, [StatusCode::OK, lost, lost, lost], "round {round}");
    }
}
