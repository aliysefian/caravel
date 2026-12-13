//! ModelViewSet behaviour against a real database: CRUD, validation, PATCH semantics, mass assignment,
//! authentication/authorization, object-level permissions, query scoping, conditional writes, audit.

mod common;

use axum::http::{Method, StatusCode, header};
use common::App;
use serde_json::json;

const NOTES: &str = "/api/v1/notes";

#[tokio::test]
async fn crud_round_trip() {
    let app = App::new().await;
    let r = app
        .send(
            Method::POST,
            NOTES,
            Some("alice"),
            Some(json!({"title": "First", "body": "hello", "rank": 3})),
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    let id = r.body["id"].as_i64().unwrap();
    assert_eq!(r.body["owner"], "alice", "owner comes from the hook, not the client");
    assert_eq!(r.body["locked"], false);
    assert_eq!(r.headers[header::LOCATION], format!("notes/{id}"));
    let created_tag = r.headers[header::ETAG].to_str().unwrap().to_owned();

    let item = format!("{NOTES}/{id}");
    let r = app.get(&item, Some("alice")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers[header::ETAG].to_str().unwrap(), created_tag, "ETag is stable for an unchanged row");
    let r = app.send(Method::GET, &item, Some("alice"), None, &[("if-none-match", &created_tag)]).await;
    assert_eq!(r.status, StatusCode::NOT_MODIFIED);
    assert_eq!(r.headers[header::ETAG], created_tag);

    let r = app
        .send(
            Method::PUT,
            &item,
            Some("alice"),
            Some(json!({"title": "Second", "body": "b", "rank": 9, "score": 5})),
            &[("if-match", &created_tag)],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(
        (r.body["title"].as_str(), r.body["rank"].as_i64(), r.body["score"].as_i64()),
        (Some("Second"), Some(9), Some(5))
    );
    let tag2 = r.headers[header::ETAG].to_str().unwrap().to_owned();
    assert_ne!(tag2, created_tag);

    let r = app.send(Method::DELETE, &item, Some("alice"), None, &[("if-match", &tag2)]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(app.get(&item, Some("alice")).await.status, StatusCode::NOT_FOUND);
    assert_eq!(app.count().await, 0, "really deleted from the database");

    let events: Vec<_> = app
        .audit
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|e| (e.event.clone(), e.actor.clone(), e.resource.clone()))
        .collect();
    assert_eq!(
        events,
        vec![
            ("create".into(), "alice".into(), Some("notes".into())),
            ("update".into(), "alice".into(), Some("notes".into())),
            ("delete".into(), "alice".into(), Some("notes".into())),
        ]
    );
}

#[tokio::test]
async fn authentication_and_authorization_matrix() {
    let app = App::new().await;
    let id = app.seed("alice", "mine", false, 1).await;
    let item = format!("{NOTES}/{id}");
    let tag = app.etag(&item, "alice").await;
    let body = json!({"title": "x", "body": "", "rank": 1});
    let cases: Vec<(Method, String, Option<serde_json::Value>)> = vec![
        (Method::GET, NOTES.into(), None),
        (Method::POST, NOTES.into(), Some(json!({"title": "x"}))),
        (Method::GET, item.clone(), None),
        (Method::PUT, item.clone(), Some(body.clone())),
        (Method::PATCH, item.clone(), Some(json!({"title": "x"}))),
        (Method::DELETE, item.clone(), None),
    ];
    for (m, uri, b) in &cases {
        // anonymous: 401 Problem, never touches data
        let r = app.send(m.clone(), uri, None, b.clone(), &[("if-match", &tag)]).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {uri}");
        assert_eq!(r.headers[header::CONTENT_TYPE], "application/problem+json");
        assert_eq!(r.body["code"], "authentication-required");
        // bad credentials: 401 as well
        let r = app.send(m.clone(), uri, Some("ghost"), b.clone(), &[("if-match", &tag)]).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {uri} ghost");
    }
    // another user's object does not exist for them (query scoping → 404, not 403)
    for (m, uri, b) in &cases[2..] {
        let r = app.send(m.clone(), uri, Some("bob"), b.clone(), &[("if-match", &tag)]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{m} {uri} as bob");
    }
    assert_eq!(app.count().await, 1, "nothing was created or deleted by the rejected calls");
    assert_eq!(app.get(&item, Some("alice")).await.body["title"], "mine");
}

#[tokio::test]
async fn query_scoping_applies_before_counting_and_pagination() {
    let app = App::new().await;
    for i in 0..5 {
        app.seed("alice", &format!("a{i}"), false, i).await;
    }
    for i in 0..3 {
        app.seed("bob", &format!("b{i}"), false, i).await;
    }
    let r = app.get(&format!("{NOTES}?page_size=2"), Some("alice")).await;
    assert_eq!(
        (r.body["count"].as_u64(), r.body["total_pages"].as_u64()),
        (Some(5), Some(3)),
        "bob's rows are not counted"
    );
    assert!(r.body["results"].as_array().unwrap().iter().all(|n| n["owner"] == "alice"));
    // Filtering for someone else's rows cannot widen the scope.
    let r = app.get(&format!("{NOTES}?owner=bob"), Some("alice")).await;
    assert_eq!(r.body["count"], 0);
    assert_eq!(app.get(NOTES, Some("root")).await.body["count"], 8, "superuser scope is unrestricted");
}

#[tokio::test]
async fn object_level_permission_blocks_writes_but_not_reads() {
    let app = App::new().await;
    let id = app.seed("alice", "locked one", true, 1).await;
    let item = format!("{NOTES}/{id}");
    let tag = app.etag(&item, "alice").await;
    assert_eq!(app.get(&item, Some("alice")).await.status, StatusCode::OK);
    for (m, b) in [
        (Method::PUT, Some(json!({"title": "x", "body": "", "rank": 1}))),
        (Method::PATCH, Some(json!({"title": "x"}))),
        (Method::DELETE, None),
    ] {
        let r = app.send(m.clone(), &item, Some("alice"), b, &[("if-match", &tag)]).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{m}");
        assert_eq!(r.body["code"], "permission-denied");
    }
    assert_eq!(app.get(&item, Some("alice")).await.body["title"], "locked one");
}

#[tokio::test]
async fn bulk_update_and_delete_are_atomic_scoped_and_conditional() {
    let app = App::new().await;
    let first = app.seed("alice", "first", false, 1).await;
    let second = app.seed("alice", "second", false, 2).await;
    let locked = app.seed("alice", "locked", true, 3).await;
    let first_uri = format!("{NOTES}/{first}");
    let second_uri = format!("{NOTES}/{second}");
    let locked_uri = format!("{NOTES}/{locked}");
    let first_tag = app.etag(&first_uri, "alice").await;
    let locked_tag = app.etag(&locked_uri, "alice").await;

    let denied = app
        .send(
            Method::PATCH,
            &format!("{NOTES}/bulk"),
            Some("alice"),
            Some(json!({
                "items": [
                    {"id": first, "etag": first_tag},
                    {"id": locked, "etag": locked_tag},
                ],
                "changes": {"body": "must roll back"},
            })),
            &[],
        )
        .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{:?}", denied.body);
    assert_eq!(app.get(&first_uri, Some("alice")).await.body["body"], "");

    let first_tag = app.etag(&first_uri, "alice").await;
    let second_tag = app.etag(&second_uri, "alice").await;
    let updated = app
        .send(
            Method::PATCH,
            &format!("{NOTES}/bulk"),
            Some("alice"),
            Some(json!({
                "items": [
                    {"id": first, "etag": first_tag},
                    {"id": second, "etag": second_tag},
                ],
                "changes": {"rank": 7},
            })),
            &[],
        )
        .await;
    assert_eq!(updated.status, StatusCode::OK, "{:?}", updated.body);
    assert_eq!(updated.body["updated"], 2);
    assert_eq!(updated.body["results"].as_array().unwrap().len(), 2);

    let first_tag = app.etag(&first_uri, "alice").await;
    let stale_second = app.etag(&second_uri, "alice").await;
    let changed = app
        .send(
            Method::PATCH,
            &second_uri,
            Some("alice"),
            Some(json!({"title": "changed"})),
            &[("if-match", &stale_second)],
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK);
    let stale = app
        .send(
            Method::PATCH,
            &format!("{NOTES}/bulk"),
            Some("alice"),
            Some(json!({
                "items": [
                    {"id": first, "etag": first_tag},
                    {"id": second, "etag": stale_second},
                ],
                "changes": {"body": "not committed"},
            })),
            &[],
        )
        .await;
    assert_eq!(stale.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(app.get(&first_uri, Some("alice")).await.body["body"], "");

    let first_tag = app.etag(&first_uri, "alice").await;
    let second_tag = app.etag(&second_uri, "alice").await;
    let deleted = app
        .send(
            Method::DELETE,
            &format!("{NOTES}/bulk"),
            Some("alice"),
            Some(json!({"items": [
                {"id": first, "etag": first_tag},
                {"id": second, "etag": second_tag},
            ]})),
            &[],
        )
        .await;
    assert_eq!(deleted.status, StatusCode::OK, "{:?}", deleted.body);
    assert_eq!(deleted.body["deleted"], 2);
    assert_eq!(app.count().await, 1, "the locked row remains");
}

#[tokio::test]
async fn bulk_requests_are_bounded_and_keep_patch_mass_assignment_closed() {
    let app = App::new().await;
    let id = app.seed("alice", "mine", false, 1).await;
    let item = format!("{NOTES}/{id}");
    let tag = app.etag(&item, "alice").await;
    let bulk = format!("{NOTES}/bulk");

    let hostile = app
        .send(
            Method::PATCH,
            &bulk,
            Some("alice"),
            Some(json!({"items": [{"id": id, "etag": tag}], "changes": {"owner": "root"}})),
            &[],
        )
        .await;
    assert_eq!(hostile.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(app.get(&item, Some("alice")).await.body["owner"], "alice");

    let too_many = (0..101)
        .map(|id| json!({"id": id, "etag": "\"00000000000000000000000000000000\""}))
        .collect::<Vec<_>>();
    let response =
        app.send(Method::DELETE, &bulk, Some("alice"), Some(json!({"items": too_many})), &[]).await;
    assert_eq!(response.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        app.send(Method::DELETE, &bulk, None, Some(json!({"items": []})), &[]).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn validation_errors_are_structured_problems() {
    let app = App::new().await;
    let r = app.send(Method::POST, NOTES, Some("alice"), Some(json!({"title": "   "})), &[]).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(r.body["type"], "urn:caravel:problem:validation-error");
    assert_eq!(r.body["errors"]["title"][0], "This field may not be blank.");

    let r = app.send(Method::POST, NOTES, Some("alice"), Some(json!({"title": "x".repeat(101)})), &[]).await;
    assert_eq!(r.body["errors"]["title"][0], "Ensure this field has no more than 100 characters.");

    // Missing required field is reported against that field.
    let id = app.seed("alice", "t", false, 1).await;
    let item = format!("{NOTES}/{id}");
    let tag = app.etag(&item, "alice").await;
    let r =
        app.send(Method::PUT, &item, Some("alice"), Some(json!({"title": "t"})), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.body["errors"]["body"][0].as_str().unwrap().contains("required"), "{:?}", r.body);

    // Wrong type, not an object, not JSON, wrong content type.
    let r =
        app.send(Method::POST, NOTES, Some("alice"), Some(json!({"title": "t", "rank": "high"})), &[]).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!r.body.to_string().contains("line "), "parser positions are not echoed");

    // This range is declared on the model, not repeated in the DTO validator.
    // REST still applies it after mapping the DTO into the full candidate row.
    let r = app
        .send(Method::POST, NOTES, Some("alice"), Some(json!({"title": "model rule", "rank": 99})), &[])
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.body["errors"]["rank"][0].as_str().unwrap().contains("less than or equal"));

    let tag = app.etag(&item, "alice").await;
    let r =
        app.send(Method::PATCH, &item, Some("alice"), Some(json!({"rank": -1})), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.body["errors"]["rank"][0].as_str().unwrap().contains("greater than or equal"));

    let r = app.send(Method::POST, NOTES, Some("alice"), Some(json!(["a"])), &[]).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = app.raw(Method::POST, NOTES, Some("alice"), "application/json", "{not json").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(!r.body.to_string().contains("expected"), "serde detail is not echoed");
    let r = app.raw(Method::POST, NOTES, Some("alice"), "text/plain", "{}").await;
    assert_eq!(r.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(app.count().await, 1, "no invalid request created a row");
}

#[tokio::test]
async fn mass_assignment_is_refused_not_ignored() {
    let app = App::new().await;
    // Read-only and undeclared fields are errors on every write path.
    for body in [
        json!({"title": "t", "owner": "root"}),
        json!({"title": "t", "id": 99}),
        json!({"title": "t", "locked": true}),
    ] {
        let r = app.send(Method::POST, NOTES, Some("alice"), Some(body.clone()), &[]).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(
            r.body["errors"][body.as_object().unwrap().keys().find(|k| *k != "title").unwrap().as_str()][0],
            "Unknown or read-only field."
        );
    }
    assert_eq!(app.count().await, 0);

    let id = app.seed("alice", "t", false, 1).await;
    let item = format!("{NOTES}/{id}");
    let tag = app.etag(&item, "alice").await;
    for (m, body) in [
        (Method::PATCH, json!({"owner": "bob"})),
        (Method::PATCH, json!({"locked": true})),
        (Method::PATCH, json!({"id": 5})),
        (Method::PUT, json!({"title": "t", "body": "", "rank": 1, "owner": "bob"})),
    ] {
        let r = app.send(m.clone(), &item, Some("alice"), Some(body.clone()), &[("if-match", &tag)]).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{m} {body}");
    }
    let r = app.get(&item, Some("alice")).await;
    assert_eq!((r.body["owner"].as_str(), r.body["locked"].as_bool()), (Some("alice"), Some(false)));
}

#[tokio::test]
async fn patch_distinguishes_missing_null_and_value() {
    let app = App::new().await;
    let r = app
        .send(
            Method::POST,
            NOTES,
            Some("alice"),
            Some(json!({"title": "keep", "body": "b", "rank": 4, "score": 10})),
            &[],
        )
        .await;
    let item = format!("{NOTES}/{}", r.body["id"]);

    let patch = |body: serde_json::Value| {
        let item = item.clone();
        let app = &app;
        async move {
            let tag = app.etag(&item, "alice").await;
            app.send(Method::PATCH, &item, Some("alice"), Some(body), &[("if-match", &tag)]).await
        }
    };

    // Empty patch changes nothing.
    let r = patch(json!({})).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        (r.body["title"].as_str(), r.body["rank"].as_i64(), r.body["score"].as_i64()),
        (Some("keep"), Some(4), Some(10))
    );
    // A value changes only that field.
    let r = patch(json!({"rank": 7})).await;
    assert_eq!(
        (r.body["title"].as_str(), r.body["rank"].as_i64(), r.body["score"].as_i64()),
        (Some("keep"), Some(7), Some(10))
    );
    // Explicit null clears a nullable column…
    let r = patch(json!({"score": null})).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body["score"].is_null());
    assert_eq!(r.body["rank"], 7, "other fields untouched");
    // …and is refused on a required one.
    let r = patch(json!({"title": null})).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(r.body["errors"]["title"][0], "This field may not be null.");
    assert_eq!(app.get(&item, Some("alice")).await.body["title"], "keep");
}

#[tokio::test]
async fn conditional_writes() {
    let app = App::new().await;
    let id = app.seed("alice", "t", false, 1).await;
    let item = format!("{NOTES}/{id}");
    let tag = app.etag(&item, "alice").await;
    let put = json!({"title": "new", "body": "", "rank": 2});

    // Required by default.
    let r = app.send(Method::PUT, &item, Some("alice"), Some(put.clone()), &[]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_REQUIRED);
    let r = app.send(Method::DELETE, &item, Some("alice"), None, &[]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_REQUIRED);
    // Wrong / malformed.
    let r =
        app.send(Method::PUT, &item, Some("alice"), Some(put.clone()), &[("if-match", "\"deadbeef\"")]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED);
    for bad in ["*", "deadbeef", "\"a\", \"b\""] {
        let r = app.send(Method::PUT, &item, Some("alice"), Some(put.clone()), &[("if-match", bad)]).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(app.get(&item, Some("alice")).await.body["title"], "t", "nothing written by refused calls");

    // A stale tag (someone else changed the row) is refused; the fresh one works.
    let r =
        app.send(Method::PATCH, &item, Some("alice"), Some(json!({"rank": 5})), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::OK);
    let r =
        app.send(Method::PATCH, &item, Some("alice"), Some(json!({"rank": 6})), &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED, "stale ETag");
    let r = app.send(Method::DELETE, &item, Some("alice"), None, &[("if-match", &tag)]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(app.count().await, 1);
}

#[tokio::test]
async fn optional_if_match_policy() {
    let app = App::with(Default::default(), |r, db| {
        r.viewset(
            caravel_rest::ViewSet::new(common::NoteResource, db).if_match(caravel_rest::IfMatch::Optional),
        )
    })
    .await;
    let id = app.seed("alice", "t", false, 1).await;
    let item = format!("{NOTES}/{id}");
    let r = app.send(Method::PATCH, &item, Some("alice"), Some(json!({"rank": 2})), &[]).await;
    assert_eq!(r.status, StatusCode::OK);
    // …but a supplied header is still enforced.
    let r = app
        .send(Method::PATCH, &item, Some("alice"), Some(json!({"rank": 3})), &[("if-match", "\"00\"")])
        .await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED);
}

#[tokio::test]
async fn invalid_ids_are_404_and_methods_are_restricted() {
    let app = App::new().await;
    for id in ["abc", "-1", "99999999999999999999", "1%27", "0"] {
        let r = app.get(&format!("{NOTES}/{id}"), Some("root")).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{id}");
        assert_eq!(r.headers[header::CONTENT_TYPE], "application/problem+json");
    }
    let r = app.send(Method::PUT, NOTES, Some("root"), Some(json!({})), &[]).await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(r.body["code"], "method-not-allowed");
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/problem+json");
    let allow = r.headers[header::ALLOW].to_str().unwrap();
    assert!(
        allow.contains("GET") && allow.contains("POST") && !allow.contains("PUT"),
        "Allow lists exactly the routed methods: {allow}"
    );
    let r = app.send(Method::POST, &format!("{NOTES}/1"), Some("root"), Some(json!({})), &[]).await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn internal_errors_do_not_leak() {
    let app = App::new().await;
    // Break the table underneath the API: the failure must surface as an opaque 500.
    use caravel_orm::sea_orm::ConnectionTrait;
    app.db.execute_unprepared("DROP TABLE rest_notes").await.unwrap();
    let r = app.get(NOTES, Some("root")).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(r.body["code"], "internal-error");
    let text = r.body.to_string().to_lowercase();
    for leak in ["rest_notes", "no such table", "sqlite", "select", "relation", "postgres"] {
        assert!(!text.contains(leak), "leaked {leak}: {text}");
    }
}

#[tokio::test]
async fn nul_characters_are_refused_not_stored_or_500() {
    let app = App::new().await;
    for body in [json!({"title": "a\u{0}b"}), json!({"title": "ok", "body": "x\u{0}"})] {
        let r = app.send(Method::POST, NOTES, Some("alice"), Some(body), &[]).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", r.body);
    }
    assert_eq!(app.count().await, 0);
}
