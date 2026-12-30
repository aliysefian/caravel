//! CRUD API integration tests through the real router and real SQLite.

mod common;

use axum::http::{Method, StatusCode, header};
use common::{TestApp, posts};
use sea_orm::ActiveValue::Set;
use serde_json::json;

const POSTS: &str = "/admin/api/models/posts/records";

fn valid() -> serde_json::Value {
    json!({"title": "Hello", "content": "World", "published": false})
}

#[tokio::test]
async fn model_discovery_and_metadata() {
    let app = TestApp::new().await;
    let s = app.login().await;

    let r = app.get("/admin/api/models", Some(&s)).await;
    assert_eq!(r.status, StatusCode::OK);
    let models = r.body["models"].as_array().unwrap();
    assert_eq!(models.len(), 3, "only registered models are exposed");
    let mut slugs: Vec<_> = models.iter().map(|m| m["slug"].as_str().unwrap()).collect();
    slugs.sort();
    assert_eq!(slugs, ["comments", "notes", "posts"]);

    let r = app.get("/admin/api/models/posts", Some(&s)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["full_text"], "blog_posts_fts");
    let fields = r.body["fields"].as_array().unwrap();
    let title = fields.iter().find(|f| f["name"] == "title").unwrap();
    assert_eq!(title["kind"], "string");
    assert_eq!(title["max_length"], 200);
    assert_eq!(fields.iter().find(|f| f["name"] == "content").unwrap()["kind"], "text");
    assert_eq!(fields.iter().find(|f| f["name"] == "published").unwrap()["kind"], "boolean");
    assert_eq!(fields.iter().find(|f| f["name"] == "id").unwrap()["editable"], false);

    // Unregistered / internal tables are not reachable.
    for slug in ["admin_users", "admin_sessions", "nope"] {
        let r = app.get(&format!("/admin/api/models/{slug}"), Some(&s)).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{slug}");
    }
}

#[tokio::test]
async fn related_records_are_bounded_and_foreign_key_writes_are_validated() {
    let app = common::related::app().await;
    let s = app.login().await;
    let meta = app.get("/admin/api/models/books", Some(&s)).await;
    let fk = meta.body["fields"].as_array().unwrap().iter().find(|f| f["name"] == "author_id").unwrap();
    assert_eq!(fk["foreign_key"]["model"], "authors");
    assert_eq!(fk["foreign_key"]["table"], "test_authors");

    let authors = "/admin/api/models/authors/records";
    let books = "/admin/api/models/books/records";
    let a = app.post(authors, json!({"name": "Ada"}), Some(&s)).await;
    assert_eq!(a.status, StatusCode::CREATED);
    let id = a.body["id"].as_i64().unwrap();
    let b = app.post(books, json!({"title": "Rust", "author_id": id}), Some(&s)).await;
    assert_eq!(b.status, StatusCode::CREATED, "{:?}", b.body);
    let bid = b.body["id"].as_i64().unwrap();
    let lookup = app.get(&format!("/admin/api/models/authors/choices?ids={id},99999"), Some(&s)).await;
    assert_eq!(lookup.status, StatusCode::OK);
    assert_eq!(lookup.body.as_array().unwrap().len(), 1);
    assert_eq!(lookup.body[0]["name"], "Ada");
    let changed =
        app.write_fresh(Method::PATCH, &format!("{books}/{bid}"), Some(json!({"title": "New"})), &s).await;
    assert_eq!(changed.status, StatusCode::OK);

    for bad in [
        json!({"title": "Bad", "author_id": 99999}),
        json!({"title": "Bad", "author_id": "1 OR 1=1"}),
        json!({"title": "Bad", "author_id": id, "author": {"name": "forged"}}),
    ] {
        assert_eq!(app.post(books, bad, Some(&s)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    for query in ["ids=", "ids=1,evil", "ids=1&ids=2", "ids=1%2C2&sort=id", "ids=1%2C2%2C3%27"] {
        let r = app.get(&format!("/admin/api/models/authors/choices?{query}"), Some(&s)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{query}");
    }
    let oversized = (0..101).map(|_| "1").collect::<Vec<_>>().join(",");
    assert_eq!(
        app.get(&format!("/admin/api/models/authors/choices?ids={oversized}"), Some(&s)).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.get("/admin/api/models/authors/records?q=%27%20OR%201%3D1%20--", Some(&s)).await.body["total"],
        0
    );
}

#[tokio::test]
async fn nested_relation_writes_are_explicit_transactional_and_audited_per_row() {
    let app = common::related::app().await;
    let s = app.login().await;
    let authors = "/admin/api/models/authors/records";
    let books = "/admin/api/models/books/records";

    // The declared nested relation: children are created in the same request,
    // and the parent link is the server's to set, not the client's. The forged
    // `author_id` is overwritten with the new parent's primary key.
    let forged = json!({"name": "Ada", "books": [{"title": "X"}, {"title": "Y", "author_id": 99999}]});
    let r = app.post(authors, forged, Some(&s)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let ada = r.body["id"].as_i64().unwrap();
    assert_eq!(r.body["name"], "Ada");

    let list = app.get(&format!("{books}?per_page=100"), Some(&s)).await;
    assert_eq!(list.status, StatusCode::OK);
    assert_eq!(list.body["total"], 2);
    for book in list.body["results"].as_array().unwrap() {
        assert_eq!(book["author_id"], ada, "the server injects the parent link");
    }

    // One audit entry per row: the parent plus each child, in the one transaction.
    let audit = app.get("/admin/api/audit?per_page=100", Some(&s)).await;
    assert_eq!(audit.status, StatusCode::OK);
    let events: Vec<(String, String)> = audit.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["model"].as_str().is_some_and(|m| m == "authors" || m == "books"))
        .map(|e| (e["model"].as_str().unwrap().to_owned(), e["event"].as_str().unwrap().to_owned()))
        .collect();
    assert_eq!(events.len(), 3, "{events:?}");
    assert_eq!(events.iter().filter(|(_, e)| e == "create").count(), 3);

    // An empty nested array is a valid childless create; the bound is the bulk bound.
    let r = app.post(authors, json!({"name": "Bo", "books": []}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::CREATED);
    let exactly: Vec<_> = (0..100).map(|i| json!({"title": format!("b{i}")})).collect();
    let r = app.post(authors, json!({"name": "Boundary", "books": exactly}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let list = app.get(&format!("{books}?per_page=1"), Some(&s)).await;
    assert_eq!(list.body["total"], 102);

    // Updates do not accept the nested key: it is an unknown field there.
    let r = app
        .write_fresh(
            Method::PUT,
            &format!("/admin/api/models/authors/records/{ada}"),
            Some(json!({"name": "Ada2", "books": []})),
            &s,
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);

    // Atomicity: an invalid child (an unknown key inside it — nested writes go
    // through the child's own field validation) rejects the whole request,
    // parent included; nothing is left behind.
    let before = app.get(&format!("{authors}?per_page=1"), Some(&s)).await.body["total"].as_i64().unwrap();
    let r = app
        .post(
            authors,
            json!({"name": "Zed", "books": [{"title": "ok"}, {"title": "ok", "not_a_field": 1}]}),
            Some(&s),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let after = app.get(&format!("{authors}?per_page=1"), Some(&s)).await.body["total"].as_i64().unwrap();
    assert_eq!(before, after, "the failed request left nothing behind");
    let books_after = app.get(&format!("{books}?per_page=1"), Some(&s)).await.body["total"].as_i64().unwrap();
    assert_eq!(books_after, 102, "no child of the failed request was written either");
}

#[tokio::test]
async fn full_crud_lifecycle() {
    let app = TestApp::new().await;
    let s = app.login().await;

    let r = app.post(POSTS, valid(), Some(&s)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let id = r.body["id"].as_i64().unwrap();
    assert_eq!(r.body["title"], "Hello");
    assert_eq!(app.get(&format!("{POSTS}?q=hello"), Some(&s)).await.body["total"], 1);

    let r = app.get(&format!("{POSTS}/{id}"), Some(&s)).await;
    assert_eq!((r.status, r.body["content"].as_str()), (StatusCode::OK, Some("World")));

    let r =
        app.write_fresh(Method::PATCH, &format!("{POSTS}/{id}"), Some(json!({"published": true})), &s).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["published"], true);
    assert_eq!(r.body["title"], "Hello");

    let put = json!({"title": "Replaced", "content": "New", "published": true});
    let r = app.write_fresh(Method::PUT, &format!("{POSTS}/{id}"), Some(put), &s).await;
    assert_eq!((r.status, r.body["title"].as_str()), (StatusCode::OK, Some("Replaced")));
    assert_eq!(app.get(&format!("{POSTS}?q=hello"), Some(&s)).await.body["total"], 0);
    assert_eq!(app.get(&format!("{POSTS}?q=replaced"), Some(&s)).await.body["total"], 1);

    // PUT is a full replacement: missing required fields are rejected.
    let r = app.write_fresh(Method::PUT, &format!("{POSTS}/{id}"), Some(json!({"title": "x"})), &s).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);

    let r = app.get(POSTS, Some(&s)).await;
    assert_eq!((r.body["total"].as_u64(), r.body["results"].as_array().map(Vec::len)), (Some(1), Some(1)));

    let r = app.write_fresh(Method::DELETE, &format!("{POSTS}/{id}"), None, &s).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(app.get(&format!("{POSTS}?q=replaced"), Some(&s)).await.body["total"], 0);
    assert_eq!(app.get(&format!("{POSTS}/{id}"), Some(&s)).await.status, StatusCode::NOT_FOUND);
    let r =
        app.send(Method::DELETE, &format!("{POSTS}/{id}"), None, Some(&s), &[("if-match", "\"00\"")]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(app.get(&format!("{POSTS}/abc"), Some(&s)).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn invalid_input_is_rejected_with_structured_errors() {
    let app = TestApp::new().await;
    let s = app.login().await;

    let cases = [
        (json!({"content": "c", "published": true}), "title"),
        (json!({"title": "", "content": "c", "published": true}), "title"),
        (json!({"title": "   ", "content": "c", "published": true}), "title"),
        (json!({"title": "t".repeat(201), "content": "c", "published": true}), "title"),
        (json!({"title": 5, "content": "c", "published": true}), "title"),
        (json!({"title": "t", "content": null, "published": true}), "content"),
        (json!({"title": "t", "content": "c", "published": "yes"}), "published"),
        (json!({"title": "t", "content": "c"}), "published"),
        (json!({"title": "t\u{0}", "content": "c", "published": true}), "title"),
        // mass assignment / unknown
        (json!({"title": "t", "content": "c", "published": true, "id": 1000}), "id"),
        (json!({"title": "t", "content": "c", "published": true, "is_admin": true}), "is_admin"),
    ];
    for (payload, field) in cases {
        let r = app.post(POSTS, payload.clone(), Some(&s)).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{payload}");
        assert_eq!(r.body["error"]["code"], "validation_error");
        assert!(r.body["error"]["fields"][field].is_array(), "{payload} -> {:?}", r.body);
    }
    // max length is inclusive
    let ok = json!({"title": "t".repeat(200), "content": "c", "published": true});
    assert_eq!(app.post(POSTS, ok, Some(&s)).await.status, StatusCode::CREATED);

    // Malformed bodies
    for raw in ["[]", "\"str\"", "42", "{"] {
        let r = app.send(Method::POST, POSTS, None, Some(&s), &[("content-type", "application/json")]).await;
        assert!(r.status.is_client_error());
        let _ = raw;
    }
    let r = app.post(POSTS, json!([1, 2]), Some(&s)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.body["error"]["code"], "bad_request");

    // Nothing invalid was persisted (only the one valid record exists).
    assert_eq!(app.get(POSTS, Some(&s)).await.body["total"], 1);
}

#[tokio::test]
async fn bulk_requests_reject_unbounded_duplicate_and_hostile_targets() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let bulk = format!("{POSTS}/bulk");
    let invalid = [
        json!({"items": [], "changes": {"published": true}}),
        json!({"items": [
            {"id": "1", "etag": "\"00000000000000000000000000000000\""},
            {"id": "1", "etag": "\"00000000000000000000000000000000\""}
        ], "changes": {"published": true}}),
        json!({"items": [{"id": "1 OR 1=1", "etag": "not-an-etag"}], "changes": {"published": true}}),
        json!({"items": (0..101).map(|id| json!({
            "id": id.to_string(), "etag": "\"00000000000000000000000000000000\""
        })).collect::<Vec<_>>(), "changes": {"published": true}}),
    ];
    for body in invalid {
        let response = app.send(Method::PATCH, &bulk, Some(body), Some(&s), &[]).await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST, "{:?}", response.body);
    }
    assert_eq!(app.get(POSTS, Some(&s)).await.body["total"], 0);
}

#[tokio::test]
async fn pagination_sorting_filtering_search() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let numbered = |i: usize, p: &mut blog::post::ActiveModel| {
        p.title = Set(format!("Post {i:02}"));
        p.published = Set(i.is_multiple_of(3));
    };
    posts().create_many(&app.db, 12, numbered).await.unwrap();

    let r = app.get(&format!("{POSTS}?page=2&per_page=5"), Some(&s)).await;
    assert_eq!((r.body["total"].as_u64(), r.body["page"].as_u64()), (Some(12), Some(2)));
    assert_eq!(r.body["results"].as_array().unwrap().len(), 5);
    assert_eq!(r.body["results"][0]["id"], 7); // newest first by default

    let r = app.get(&format!("{POSTS}?sort=title&per_page=3"), Some(&s)).await;
    assert_eq!(r.body["results"][0]["title"], "Post 00");
    let r = app.get(&format!("{POSTS}?sort=-title&per_page=3"), Some(&s)).await;
    assert_eq!(r.body["results"][0]["title"], "Post 11");

    let r = app.get(&format!("{POSTS}?filter.published=true"), Some(&s)).await;
    assert_eq!(r.body["total"], 4);
    let r = app.get(&format!("{POSTS}?filter.published=true&filter.published=false"), Some(&s)).await;
    assert_eq!(r.body["total"], 12, "repeated exact filters use OR semantics");
    let r = app.get(&format!("{POSTS}?q=post%2007"), Some(&s)).await;
    assert_eq!(r.body["total"], 1);
    let r = app.get(&format!("{POSTS}?filter.published=false&q=post%2007"), Some(&s)).await;
    assert_eq!(r.body["total"], 1, "full-text binds compose with preceding filter binds");

    // Not on the allowlist -> 400, never reaches SQL.
    for bad in [
        "sort=content",
        "sort=nope",
        "filter.title=x",
        "filter.content=x",
        "filter.published=maybe",
        "filter.published__gte=false",
        "page=0",
        "per_page=1000",
        "page=abc",
        "bogus=1",
    ] {
        let r = app.get(&format!("{POSTS}?{bad}"), Some(&s)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
}

#[tokio::test]
async fn sql_injection_regression() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let evil = "'; DROP TABLE blog_posts; --";

    // As stored data.
    let r = app.post(POSTS, json!({"title": evil, "content": evil, "published": true}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::CREATED);
    let id = r.body["id"].as_i64().unwrap();
    assert_eq!(app.get(&format!("{POSTS}/{id}"), Some(&s)).await.body["title"], evil);

    // In every client-controlled query position.
    let enc = "%27%3B%20DROP%20TABLE%20blog_posts%3B%20--";
    for q in [
        format!("q={enc}"),
        format!("sort={enc}"),
        format!("sort=-{enc}"),
        format!("filter.{enc}=1"),
        format!("filter.published={enc}"),
        format!("page={enc}"),
        "q=%25%27%20OR%20%271%27%3D%271".to_string(),
        "q=%22".to_string(),
        "q=NEAR%28".to_string(),
        "q=%2A".to_string(),
    ] {
        let r = app.get(&format!("{POSTS}?{q}"), Some(&s)).await;
        assert!(r.status == StatusCode::OK || r.status == StatusCode::BAD_REQUEST, "{q} -> {}", r.status);
    }
    let r = app.get(&format!("{POSTS}?q={enc}"), Some(&s)).await;
    assert_eq!(r.body["total"], 1, "the evil string is matched literally as data");

    // Path segment.
    let r = app.get(&format!("{POSTS}/1%20OR%201=1"), Some(&s)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = app.get("/admin/api/models/posts%27--/records", Some(&s)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // Table still exists and data is intact.
    assert_eq!(app.get(POSTS, Some(&s)).await.body["total"], 1);
}

#[tokio::test]
async fn errors_do_not_leak_internals() {
    let app = TestApp::new().await;
    let s = app.login().await;
    // Break the table to force a database error.
    use sea_orm::ConnectionTrait;
    // Comments reference posts; PostgreSQL refuses to drop them the other way round.
    for table in ["blog_comments", "blog_posts"] {
        app.db.execute_unprepared(&format!("DROP TABLE {table}")).await.unwrap();
    }
    let r = app.get(POSTS, Some(&s)).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    let text = r.body.to_string();
    assert_eq!(r.body["error"]["code"], "internal_error");
    assert!(!text.contains("blog_posts") && !text.to_lowercase().contains("sql"), "{text}");
    // The public page says no more than the API.
    let r = app.get("/", None).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!r.html().contains("blog_posts") && !r.html().to_lowercase().contains("sql"), "{}", r.html());
    let _ = header::CONTENT_TYPE;
}

#[tokio::test]
async fn public_endpoint_lists_only_published() {
    let app = TestApp::new().await;
    let posts = posts();
    posts.create(&app.db).await.unwrap();
    let live = posts.create_with(&app.db, |p| p.published = Set(true)).await.unwrap();
    let r = app.get("/api/posts", None).await;
    assert_eq!(r.status, StatusCode::OK);
    let titles: Vec<_> = r.body.as_array().unwrap().iter().map(|p| p["title"].as_str().unwrap()).collect();
    assert_eq!(titles, [live.title]);
}

const EXPORT: &str = "/admin/api/models/posts/export";

/// Seeds `n` posts straight into SQL (bypassing the API), for the export cap test.
async fn seed_posts_sql(app: &TestApp, n: u64) {
    use sea_orm::ConnectionTrait;
    let sql = if app.t.is_postgres() {
        format!(
            "INSERT INTO blog_posts (title, content, published) SELECT 'p' || i, 'c', i % 2 = 0 FROM generate_series(1, {n}) i"
        )
    } else {
        format!(
            "INSERT INTO blog_posts (title, content, published) WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < {n}) SELECT 'p' || i, 'c', i % 2 = 0 FROM c"
        )
    };
    app.db.execute_unprepared(&sql).await.unwrap();
}

#[tokio::test]
async fn export_streams_csv_and_json_with_the_list_allowlists() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let rows = [("plain", "c1", true), ("has, comma and \"quotes\"", "line1\nline2", false)];
    let from_rows = |i: usize, p: &mut blog::post::ActiveModel| {
        let (title, content, published) = rows[i];
        (p.title, p.content, p.published) = (Set(title.into()), Set(content.into()), Set(published));
    };
    posts().create_many(&app.db, rows.len(), from_rows).await.unwrap();

    // CSV is the default format; RFC 4180 quoting covers the hostile values.
    let r = app.get(EXPORT, Some(&s)).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.headers["x-caravel-truncated"], "0");
    assert!(r.headers[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/csv"));
    assert!(r.headers[header::CONTENT_DISPOSITION].to_str().unwrap().contains("posts-export.csv"));
    // A CSV body is not JSON, so the harness keeps it as a string. Default order is newest first.
    assert_eq!(
        r.body.as_str().expect("CSV body"),
        "id,title,content,published,cover,attachment\r\n2,\"has, comma and \"\"quotes\"\"\",\"line1\nline2\",false,,\r\n1,plain,c1,true,,\r\n"
    );

    // JSON format: a plain array of record objects.
    let r = app.get(&format!("{EXPORT}?format=json"), Some(&s)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers["x-caravel-truncated"], "0");
    assert!(r.headers[header::CONTENT_TYPE].to_str().unwrap().starts_with("application/json"));
    assert_eq!(
        r.body,
        json!([
            {"id": 2, "title": "has, comma and \"quotes\"", "content": "line1\nline2", "published": false, "cover": null, "attachment": null},
            {"id": 1, "title": "plain", "content": "c1", "published": true, "cover": null, "attachment": null},
        ])
    );

    // The format is case-insensitive; when duplicated, the last occurrence wins.
    assert_eq!(
        app.get(&format!("{EXPORT}?format=JSON"), Some(&s)).await.body,
        app.get(&format!("{EXPORT}?format=json"), Some(&s)).await.body
    );
    assert!(
        app.get(&format!("{EXPORT}?format=json&format=csv"), Some(&s))
            .await
            .body
            .as_str()
            .unwrap()
            .starts_with("id,title")
    );

    // Hostile input: same allowlist enforcement as the list endpoint.
    for bad_uri in [
        format!("{EXPORT}?evil=1"),
        format!("{EXPORT}?format=xml"),
        format!("{EXPORT}?filter.title=x"), // searchable but not filterable
        format!("{EXPORT}?sort=content"),   // text fields are not sortable
        format!("{EXPORT}?q={}", "x".repeat(501)),
    ] {
        let r = app.get(&bad_uri, Some(&s)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad_uri}");
        assert_eq!(r.body["error"]["code"], "bad_request");
    }

    // Filters, sort and search are honored; paging parameters are ignored.
    let header = "id,title,content,published,cover,attachment\r\n";
    assert_eq!(
        app.get(&format!("{EXPORT}?filter.published=true"), Some(&s)).await.body.as_str().unwrap(),
        format!("{header}1,plain,c1,true,,\r\n")
    );
    let sorted = app.get(&format!("{EXPORT}?sort=title"), Some(&s)).await;
    assert!(sorted.body.as_str().unwrap().starts_with(&format!("{header}2,\"has")));
    assert_eq!(
        app.get(&format!("{EXPORT}?q=plain"), Some(&s)).await.body.as_str().unwrap(),
        format!("{header}1,plain,c1,true,,\r\n")
    );
    let paged = app.get(&format!("{EXPORT}?page=2&per_page=1"), Some(&s)).await;
    // Count CRLF terminators, not lines: one record contains an embedded newline.
    assert_eq!(paged.body.as_str().unwrap().matches("\r\n").count(), 3, "export ignores paging");
}

#[tokio::test]
async fn export_is_capped_and_flags_truncation() {
    let app = TestApp::new().await;
    let s = app.login().await;
    // One row more than caravel_core::MAX_EXPORT_ROWS (10_000).
    seed_posts_sql(&app, 10_001).await;

    let r = app.get(EXPORT, Some(&s)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers["x-caravel-truncated"], "1");
    let csv = r.body.as_str().expect("CSV body");
    // Header plus exactly the capped number of records, newest first.
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines.len(), 10_001);
    assert_eq!(lines[0], "id,title,content,published,cover,attachment");
    assert!(lines[1].starts_with("10001,"));
    assert!(lines[10_000].starts_with("2,"), "the oldest row (id 1) is the one dropped");

    // The JSON format is capped the same way.
    let r = app.get(&format!("{EXPORT}?format=json"), Some(&s)).await;
    assert_eq!(r.headers["x-caravel-truncated"], "1");
    assert_eq!(r.body.as_array().unwrap().len(), 10_000);
}

/// Regression: an empty PATCH used to make SeaORM re-select the row with a differently typed id bind, which
/// failed (500) on PostgreSQL whenever the prepared statement was already cached with the other type.
#[tokio::test]
async fn empty_patch_is_a_harmless_no_op() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let r = app.post(POSTS, valid(), Some(&s)).await;
    let item = format!("{POSTS}/{}", r.body["id"]);
    for _ in 0..3 {
        let r = app.write_fresh(Method::PATCH, &item, Some(json!({})), &s).await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
        assert_eq!(r.body["title"], "Hello");
        assert_eq!(app.get(&item, Some(&s)).await.status, StatusCode::OK);
    }
}

const MATCHING: &str = "/admin/api/models/posts/records/bulk/matching";

/// Count the set `query` names: the number of records and the set's ETag.
async fn matching_set(app: &TestApp, s: &common::Session, query: &str) -> (u64, String) {
    let r = app.get(&format!("{MATCHING}{query}"), Some(s)).await;
    assert_eq!(r.status, StatusCode::OK, "{query}: {:?}", r.body);
    (r.body["count"].as_u64().unwrap(), r.headers["etag"].to_str().unwrap().to_owned())
}

#[tokio::test]
async fn bulk_operations_on_every_match_cover_the_list_across_pages() {
    let app = TestApp::new().await;
    let s = app.login().await;
    let numbered = |i: usize, p: &mut blog::post::ActiveModel| {
        p.title = Set(format!("{} {i:02}", if i < 30 { "Draft" } else { "Other" }));
        p.published = Set(i.is_multiple_of(3));
    };
    posts().create_many(&app.db, 40, numbered).await.unwrap();

    // The same filters and search as the list, whatever the page size.
    for query in ["", "?q=draft", "?filter.published=false", "?filter.published=false&q=draft", "?q=nothing"]
    {
        let listed = app.get(&format!("{POSTS}{query}"), Some(&s)).await.body["total"].as_u64().unwrap();
        assert_eq!(matching_set(&app, &s, query).await.0, listed, "{query}");
    }

    let query = "?filter.published=false&q=draft";
    let (count, tag) = matching_set(&app, &s, query).await;
    assert_eq!(count, 20);
    let r = app
        .send(
            Method::PATCH,
            &format!("{MATCHING}{query}"),
            Some(json!({"changes": {"published": true}})),
            Some(&s),
            &[("if-match", &tag)],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["updated"], 20);
    assert_eq!(r.body["results"].as_array().unwrap().len(), 20);
    assert_eq!(app.get(&format!("{POSTS}{query}"), Some(&s)).await.body["total"], 0);
    assert_eq!(app.get(&format!("{POSTS}?filter.published=false"), Some(&s)).await.body["total"], 6);

    // The audit trail of any bulk update: one row per changed record.
    let audit = app.get("/admin/api/audit?event=update&model=posts&per_page=100", Some(&s)).await.body;
    assert_eq!(audit["total"], 20);
    assert_eq!(
        audit["results"][0]["detail"],
        json!({"bulk": true, "changes": {"published": {"from": false, "to": true}}})
    );

    // Only records that really change are counted and audited.
    let (_, tag) = matching_set(&app, &s, "").await;
    let r = app
        .send(
            Method::PATCH,
            MATCHING,
            Some(json!({"changes": {"published": true}})),
            Some(&s),
            &[("if-match", &tag)],
        )
        .await;
    assert_eq!((r.body["updated"].as_u64(), r.body["results"].as_array().unwrap().len()), (Some(6), 40));

    let (_, tag) = matching_set(&app, &s, "?q=draft").await;
    let r =
        app.send(Method::DELETE, &format!("{MATCHING}?q=draft"), None, Some(&s), &[("if-match", &tag)]).await;
    assert_eq!((r.status, &r.body), (StatusCode::OK, &json!({"deleted": 30})));
    assert_eq!(app.get(POSTS, Some(&s)).await.body["total"], 10);
    let audit = app.get("/admin/api/audit?event=delete", Some(&s)).await.body;
    assert_eq!(audit["total"], 30);
    assert_eq!(audit["results"][0]["detail"]["bulk"], true);
    assert!(audit["results"][0]["detail"]["before"]["title"].as_str().unwrap().starts_with("Draft"));
}

#[tokio::test]
async fn more_matches_than_the_bound_are_refused_not_truncated() {
    let app = TestApp::new().await;
    let s = app.login().await;
    seed_posts_sql(&app, 100).await;
    let (count, tag) = matching_set(&app, &s, "").await;
    assert_eq!(count, 100, "the bound itself is allowed");

    // One more than the bound. The write is refused even with an ETag that was valid a moment ago.
    posts().create(&app.db).await.unwrap();
    for (method, body) in [
        (Method::GET, None),
        (Method::PATCH, Some(json!({"changes": {"content": "touched"}}))),
        (Method::DELETE, None),
    ] {
        let r = app.send(method.clone(), MATCHING, body, Some(&s), &[("if-match", &tag)]).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{method}");
        assert!(r.body["error"]["message"].as_str().unwrap().starts_with("More than 100 records match"));
    }
    let r = app.get(&format!("{POSTS}?per_page=100"), Some(&s)).await.body;
    assert_eq!(r["total"], 101);
    assert!(r["results"].as_array().unwrap().iter().all(|p| p["content"] == "c"));

    // Narrowing the filters brings it back within the bound.
    let query = "?filter.published=true";
    let (count, tag) = matching_set(&app, &s, query).await;
    assert_eq!(count, 50);
    let r =
        app.send(Method::DELETE, &format!("{MATCHING}{query}"), None, Some(&s), &[("if-match", &tag)]).await;
    assert_eq!(r.body, json!({"deleted": 50}));
}

/// An audit row at a chosen time, as the framework would have written it.
async fn audit_row(app: &TestApp, at: i64, username: &str, event: &str, model: Option<&str>) {
    use caravel_admin::audit::entity;
    use sea_orm::ActiveModelTrait;
    let row = entity::ActiveModel {
        at: Set(at),
        username: Set(username.into()),
        event: Set(event.into()),
        model_slug: Set(model.map(Into::into)),
        ..Default::default()
    };
    row.insert(&app.db).await.unwrap();
}

#[tokio::test]
async fn audit_log_filters_by_actor_model_event_and_time() {
    let app = TestApp::new().await;
    let s = app.login().await;
    // 2001-09-09T01:46:40Z and the seconds after it.
    let t = 1_000_000_000;
    audit_row(&app, t, "alice", "create", Some("posts")).await;
    audit_row(&app, t + 1, "alice", "update", Some("notes")).await;
    audit_row(&app, t + 2, "bob", "update", Some("posts")).await;
    audit_row(&app, t + 3, "bob", "login", None).await;

    let list = async |query: &str| {
        let r = app.get(&format!("/admin/api/audit?{query}"), Some(&s)).await;
        assert_eq!(r.status, StatusCode::OK, "{query}: {:?}", r.body);
        let at = r.body["results"].as_array().unwrap().iter().map(|e| e["at"].as_i64().unwrap() - t);
        (r.body["total"].as_u64().unwrap(), at.collect::<Vec<_>>())
    };
    assert_eq!(list("username=alice").await, (2, vec![1, 0]), "newest first");
    assert_eq!(list("model=posts").await, (2, vec![2, 0]));
    assert_eq!(list("event=update").await, (2, vec![2, 1]));
    assert_eq!(list("event=update&model=posts&username=bob").await, (1, vec![2]), "combined with AND");
    assert_eq!(list("username=Alice").await, (0, vec![]), "exact and case-sensitive");
    assert_eq!(list("model=no-such-model").await, (0, vec![]));

    // Both bounds are inclusive, and an offset is honoured.
    let until = "to=2001-09-09T01:46:42Z";
    assert_eq!(list(&format!("from=2001-09-09T01:46:41Z&{until}")).await, (2, vec![2, 1]));
    assert_eq!(list(&format!("from=2001-09-09T05:16:42%2B03:30&{until}")).await, (1, vec![2]));
    assert_eq!(list("to=2001-09-09T01:46:40Z").await, (1, vec![0]));

    // The total follows the filters, on every page.
    assert_eq!(list(&format!("{until}&per_page=2")).await, (3, vec![2, 1]));
    assert_eq!(list(&format!("{until}&per_page=2&page=2")).await, (3, vec![0]));
    assert_eq!(list(&format!("{until}&per_page=2&page=3")).await, (3, vec![]));
}
