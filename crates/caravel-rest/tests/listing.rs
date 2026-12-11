//! Pagination boundaries, filtering, ordering, search and SQL-injection regressions.

mod common;

use axum::http::StatusCode;
use caravel_rest::{RestConfig, ViewSet};
use common::{AlternateNoteResource, App};

const NOTES: &str = "/api/v1/notes";

async fn seeded() -> App {
    let app = App::new().await;
    for i in 1..=7 {
        app.seed("alice", &format!("note {i}"), i % 2 == 0, i * 10).await;
    }
    app.seed("alice", "100% real_deal", false, 5).await;
    app
}

fn titles(r: &common::Resp) -> Vec<String> {
    r.body["results"].as_array().unwrap().iter().map(|n| n["title"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn pagination_boundaries() {
    let app = seeded().await;
    let r = app.get(&format!("{NOTES}?page_size=3"), Some("alice")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        (
            r.body["count"].as_u64(),
            r.body["page"].as_u64(),
            r.body["page_size"].as_u64(),
            r.body["total_pages"].as_u64()
        ),
        (Some(8), Some(1), Some(3), Some(3))
    );
    assert!(r.body["previous"].is_null());
    assert_eq!(r.body["next"], format!("{NOTES}?page_size=3&page=2"));
    assert_eq!(r.body["next_page"], 2);
    assert_eq!(r.body["results"].as_array().unwrap().len(), 3);

    let last = app.get(&format!("{NOTES}?page_size=3&page=3"), Some("alice")).await;
    assert_eq!(last.body["results"].as_array().unwrap().len(), 2);
    assert!(last.body["next"].is_null());
    assert_eq!(last.body["previous"], format!("{NOTES}?page_size=3&page=2"));
    assert_eq!(last.body["previous_page"], 2);

    // Beyond the end: an empty page, not an error; `previous` never points past the last page.
    let past = app.get(&format!("{NOTES}?page_size=3&page=50"), Some("alice")).await;
    assert_eq!(past.status, StatusCode::OK);
    assert_eq!(past.body["results"], serde_json::json!([]));
    assert_eq!(past.body["previous"], format!("{NOTES}?page_size=3&page=3"));
    assert_eq!(past.body["previous_page"], 3);

    let empty = app.get(&format!("{NOTES}?search=not-found"), Some("alice")).await;
    assert_eq!(empty.body["count"], 0);
    assert!(empty.body["next"].is_null());
    assert!(empty.body["previous"].is_null());
    let empty_late = app.get(&format!("{NOTES}?search=not-found&page=50"), Some("alice")).await;
    assert_eq!(empty_late.body["count"], 0);
    assert!(empty_late.body["previous"].is_null());

    // Exactly the maximum is fine, one more is refused.
    assert_eq!(app.get(&format!("{NOTES}?page_size=100"), Some("alice")).await.status, StatusCode::OK);
    for bad in [
        "page=0",
        "page=-1",
        "page=abc",
        "page=1.5",
        "page_size=0",
        "page_size=101",
        "page_size=-5",
        "page=18446744073709551615&page_size=100",
        "page=9223372036854775807&page_size=100",
        "page=",
    ] {
        let r = app.get(&format!("{NOTES}?{bad}"), Some("alice")).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(r.body["code"], "invalid-request");
    }
}

#[tokio::test]
async fn pagination_links_preserve_query_and_can_be_followed() {
    let app = seeded().await;
    let first = app.get(&format!("{NOTES}?search=note%20&ordering=-rank&page_size=2"), Some("alice")).await;
    assert_eq!(first.body["count"], 7);
    assert_eq!(first.body["next"], format!("{NOTES}?search=note+&ordering=-rank&page_size=2&page=2"));
    let second = app.get(first.body["next"].as_str().unwrap(), Some("alice")).await;
    assert_eq!(second.body["count"], 7);
    assert_eq!(second.body["page"], 2);
    assert_eq!(second.body["previous"], format!("{NOTES}?search=note+&ordering=-rank&page_size=2&page=1"));
    let back = app.get(second.body["previous"].as_str().unwrap(), Some("alice")).await;
    assert_eq!(titles(&back), titles(&first));

    let literal = app.get(&format!("{NOTES}?search=%25&page_size=1"), Some("alice")).await;
    assert_eq!(literal.body["count"], 1);
    assert!(literal.body["next"].is_null());
}

#[tokio::test]
async fn limit_offset_pagination_is_followable_and_documented() {
    let app = App::with(
        RestConfig {
            docs: caravel_rest::DocsConfig { access: caravel_rest::DocsAccess::Public, ..Default::default() },
            ..Default::default()
        },
        |router, db| router.viewset(ViewSet::new(AlternateNoteResource::limit_offset(), db)),
    )
    .await;
    for i in 1..=7 {
        app.seed("alice", &format!("limit note {i}"), false, i).await;
    }

    let first = app.get(&format!("{NOTES}?limit=3"), Some("alice")).await;
    assert_eq!(first.status, StatusCode::OK);
    assert_eq!((first.body["count"].as_u64(), first.body["limit"].as_u64()), (Some(7), Some(3)));
    assert_eq!(first.body["offset"], 0);
    assert!(first.body["previous"].is_null());
    assert_eq!(first.body["next"], format!("{NOTES}?limit=3&offset=3"));

    let second = app.get(first.body["next"].as_str().unwrap(), Some("alice")).await;
    assert_eq!(second.body["offset"], 3);
    assert_eq!(second.body["previous"], format!("{NOTES}?limit=3&offset=0"));
    let last = app.get(second.body["next"].as_str().unwrap(), Some("alice")).await;
    assert_eq!(last.body["results"].as_array().unwrap().len(), 1);
    assert!(last.body["next"].is_null());

    for bad in ["limit=0", "limit=11", "offset=-1", "offset=18446744073709551615"] {
        assert_eq!(app.get(&format!("{NOTES}?{bad}"), Some("alice")).await.status, StatusCode::BAD_REQUEST);
    }

    let document = app.get("/openapi.json", None).await;
    assert_eq!(document.status, StatusCode::OK);
    let names: Vec<_> = document.body["paths"][NOTES]["get"]["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|parameter| parameter["name"].as_str())
        .collect();
    assert!(names.contains(&"limit"));
    assert!(names.contains(&"offset"));
    assert!(!names.contains(&"page"));
}

#[tokio::test]
async fn cursor_pagination_is_stable_reversible_and_documented() {
    let app = App::with(
        RestConfig {
            docs: caravel_rest::DocsConfig { access: caravel_rest::DocsAccess::Public, ..Default::default() },
            ..Default::default()
        },
        |router, db| router.viewset(ViewSet::new(AlternateNoteResource::cursor(), db)),
    )
    .await;
    for i in 1..=7 {
        app.seed("alice", &format!("cursor note {i}"), false, i).await;
    }

    let first = app.get(&format!("{NOTES}?page_size=3"), Some("alice")).await;
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    assert_eq!(first.body["count"], 7);
    assert_eq!(titles(&first), ["cursor note 7", "cursor note 6", "cursor note 5"]);
    assert!(first.body["previous"].is_null());

    let second = app.get(first.body["next"].as_str().unwrap(), Some("alice")).await;
    assert_eq!(titles(&second), ["cursor note 4", "cursor note 3", "cursor note 2"]);
    assert!(second.body["next"].is_string());
    assert!(second.body["previous"].is_string());
    let back = app.get(second.body["previous"].as_str().unwrap(), Some("alice")).await;
    assert_eq!(titles(&back), titles(&first));

    let last = app.get(second.body["next"].as_str().unwrap(), Some("alice")).await;
    assert_eq!(titles(&last), ["cursor note 1"]);
    assert!(last.body["next"].is_null());
    let previous = app.get(last.body["previous"].as_str().unwrap(), Some("alice")).await;
    assert_eq!(titles(&previous), titles(&second));

    for bad in ["cursor=garbage", "cursor=00", "page_size=0", "page_size=11", "ordering=rank"] {
        assert_eq!(
            app.get(&format!("{NOTES}?{bad}"), Some("alice")).await.status,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    let oversized_pk = format!("cursor=663a{}", "39".repeat(30));
    assert_eq!(
        app.get(&format!("{NOTES}?{oversized_pk}"), Some("alice")).await.status,
        StatusCode::BAD_REQUEST
    );

    let document = app.get("/openapi.json", None).await;
    let names: Vec<_> = document.body["paths"][NOTES]["get"]["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|parameter| parameter["name"].as_str())
        .collect();
    assert!(names.contains(&"cursor"));
    assert!(names.contains(&"page_size"));
    assert!(!names.contains(&"ordering"));
}

#[tokio::test]
async fn pages_partition_the_result_set_without_overlap() {
    let app = seeded().await;
    let mut seen = vec![];
    for page in 1..=4 {
        let r = app.get(&format!("{NOTES}?page_size=2&page={page}&ordering=rank"), Some("alice")).await;
        seen.extend(titles(&r));
    }
    assert_eq!(seen.len(), 8);
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 8, "no duplicates across pages: {seen:?}");
}

#[tokio::test]
async fn filters_and_operators() {
    let app = seeded().await;
    let count = |q: &'static str| {
        let app = &app;
        async move {
            let r = app.get(&format!("{NOTES}?{q}"), Some("alice")).await;
            assert_eq!(r.status, StatusCode::OK, "{q}: {:?}", r.body);
            r.body["count"].as_u64().unwrap()
        }
    };
    assert_eq!(count("locked=true").await, 3);
    assert_eq!(count("locked=false").await, 5);
    assert_eq!(count("locked=1").await, 3);
    assert_eq!(count("rank=30").await, 1);
    assert_eq!(count("rank__gt=30").await, 4);
    assert_eq!(count("rank__gte=30").await, 5);
    assert_eq!(count("rank__lt=10").await, 1);
    assert_eq!(count("rank__lte=10").await, 2);
    assert_eq!(count("rank__gte=10&rank__lt=40").await, 3);
    assert_eq!(count("title__startswith=NOTE").await, 7, "case-insensitive");
    assert_eq!(count("title__contains=7").await, 1);
    assert_eq!(count("owner=alice&locked=true&rank__gt=20").await, 2);
    assert_eq!(count("search=NOTE%203").await, 1);
}

#[tokio::test]
async fn like_wildcards_in_client_input_are_literals() {
    let app = seeded().await;
    let count = |q: &'static str| {
        let app = &app;
        async move { app.get(&format!("{NOTES}?{q}"), Some("alice")).await.body["count"].as_u64().unwrap() }
    };
    assert_eq!(count("search=%25").await, 1, "% matches only the literal percent sign");
    assert_eq!(count("search=_").await, 1, "_ matches only the literal underscore");
    assert_eq!(count("title__contains=%25").await, 1);
    assert_eq!(count("title__startswith=%25").await, 0);
    assert_eq!(count("search=%5C").await, 0, "backslash is escaped too");
}

#[tokio::test]
async fn invalid_filters_are_rejected_with_400() {
    let app = seeded().await;
    for bad in [
        "nope=1",                                  // unknown field
        "body=x",                                  // model field, but not filterable
        "id=1",                                    // primary key is not filterable
        "locked=maybe",                            // malformed boolean
        "rank=ten",                                // malformed integer
        "rank__regex=1",                           // unknown operator
        "rank__contains=1",                        // operator not valid for the type
        "locked__gt=1",                            // range on a boolean
        "owner__contains=a",                       // operator not allowed on this field
        "rank__gt__lt=1",                          // garbage
        "title__startswith=a&title__startswith=b", // duplicate parameter
        "rank=1&rank=2",
        "__=1",
        "=1",
    ] {
        let r = app.get(&format!("{NOTES}?{bad}"), Some("alice")).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}: {:?}", r.body);
    }
    let r = app.get(&format!("{NOTES}?rank={}", "9".repeat(30)), Some("alice")).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "integer overflow");
    let r = app.get(&format!("{NOTES}?title__contains={}", "a".repeat(201)), Some("alice")).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "oversized value");
    let r = app.get(&format!("{NOTES}?search={}", "a".repeat(101)), Some("alice")).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn ordering_is_allowlisted_and_deterministic() {
    let app = seeded().await;
    let r = app.get(&format!("{NOTES}?ordering=rank"), Some("alice")).await;
    let ranks: Vec<_> =
        r.body["results"].as_array().unwrap().iter().map(|n| n["rank"].as_i64().unwrap()).collect();
    assert_eq!(ranks, vec![5, 10, 20, 30, 40, 50, 60, 70]);
    let r = app.get(&format!("{NOTES}?ordering=-rank,title"), Some("alice")).await;
    assert_eq!(r.body["results"][0]["rank"], 70);
    // Default: newest first.
    let r = app.get(NOTES, Some("alice")).await;
    assert_eq!(r.body["results"][0]["title"], "100% real_deal");

    for bad in [
        "body",
        "owner",
        "score",
        "nope",
        "rank,rank",
        "rank,,title",
        "",
        "-",
        "rank,title,id,rank",
        "id;DROP TABLE rest_notes",
        "rank DESC",
    ] {
        let r = app.get(&format!("{NOTES}?ordering={}", bad.replace(' ', "%20")), Some("alice")).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "ordering={bad}");
    }
    // All three allowlisted keys together are fine (the limit is on distinct keys, max 3).
    let r = app.get(&format!("{NOTES}?ordering=rank,title,id"), Some("alice")).await;
    assert_eq!(r.status, StatusCode::OK);
}

#[tokio::test]
async fn sql_injection_attempts_are_inert() {
    let app = seeded().await;
    let before = app.count().await;
    let payloads = [
        "'; DROP TABLE rest_notes; --",
        "' OR '1'='1",
        "1 OR 1=1",
        "1; DELETE FROM rest_notes",
        "\" OR \"\"=\"",
        "%27%3B%20DROP%20TABLE%20rest_notes%3B--",
        "\\'; --",
        "1) UNION SELECT owner FROM rest_notes --",
    ];
    for p in payloads {
        let enc = p
            .replace('%', "%25")
            .replace(' ', "%20")
            .replace('\'', "%27")
            .replace(';', "%3B")
            .replace('"', "%22")
            .replace('\\', "%5C")
            .replace('=', "%3D")
            .replace('&', "%26")
            .replace('#', "%23")
            .replace('+', "%2B");
        let enc = if p.starts_with("%27") { p.to_owned() } else { enc };
        for q in [
            format!("search={enc}"),
            format!("title__contains={enc}"),
            format!("title__startswith={enc}"),
            format!("owner={enc}"),
            format!("rank={enc}"),
            format!("locked={enc}"),
            format!("ordering={enc}"),
            format!("{enc}=1"),
            format!("page={enc}"),
        ] {
            let r = app.get(&format!("{NOTES}?{q}"), Some("alice")).await;
            assert!(
                matches!(r.status, StatusCode::OK | StatusCode::BAD_REQUEST),
                "{q} → {} {:?}",
                r.status,
                r.body
            );
            if r.status == StatusCode::OK && q.starts_with("owner=") {
                assert_eq!(r.body["count"], 0, "quoted payloads match nothing: {q}");
            }
        }
        // …and in path ids and bodies.
        assert_eq!(app.get(&format!("{NOTES}/{enc}"), Some("alice")).await.status, StatusCode::NOT_FOUND);
    }
    let r = app
        .send(
            axum::http::Method::POST,
            NOTES,
            Some("alice"),
            Some(serde_json::json!({"title": "x'); DROP TABLE rest_notes; --"})),
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(r.body["title"], "x'); DROP TABLE rest_notes; --", "stored verbatim as data");
    assert_eq!(app.count().await, before + 1, "the table is intact");
}
