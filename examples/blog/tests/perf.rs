//! M6-06 performance semantics: list-total caching, FTS relevance ranking and
//! streaming exports.
//!
//! The count cache trades a bounded amount of staleness for throughput. These
//! tests pin the correctness contract around it:
//!
//! * a write makes the affected total exact immediately (invalidation),
//! * the cache key never mixes two different counted sets — filters, search
//!   terms and caller identity all separate entries,
//! * FTS relevance ranking orders search results (list only; exports keep the
//!   deterministic order), and an explicit sort always wins over ranking,
//! * hostile search input cannot inject FTS/SQL syntax.

mod common;

use axum::http::{Method, StatusCode};
use caravel_admin::permissions::{self, Action};
use common::TestApp;
use serde_json::{Value, json};

const POSTS: &str = "/admin/api/models/posts/records";
const NOTES: &str = "/admin/api/models/notes/records";
const REST_POSTS: &str = "/api/v1/posts";
const REST_NOTES: &str = "/api/v1/notes";

fn valid(title: &str) -> Value {
    json!({"title": title, "content": "World", "published": false})
}

async fn grant_notes(app: &TestApp, names: &[&str]) {
    for name in names {
        permissions::grant(&app.db, name, "notes", &[Action::View, Action::Add]).await.unwrap();
    }
}

/// A list total is exact the moment a write lands: no waiting, no TTL.
#[tokio::test]
async fn list_total_is_exact_immediately_after_writes() {
    let app = TestApp::new().await;
    let s = app.login().await;

    assert_eq!(app.get(POSTS, Some(&s)).await.body["total"], 0);
    let mut ids = Vec::new();
    for title in ["one", "two", "three"] {
        let r = app.post(POSTS, valid(title), Some(&s)).await;
        assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
        ids.push(r.body["id"].as_i64().unwrap());
    }
    // Every create invalidated the cached total: still exact, never 2-of-3.
    assert_eq!(app.get(POSTS, Some(&s)).await.body["total"], 3);

    // A content-only update does not change the total.
    let etag = app.etag(&format!("{POSTS}/{}", ids[0]), &s).await;
    let r = app
        .send(
            Method::PATCH,
            &format!("{POSTS}/{}", ids[0]),
            Some(json!({"content": "changed"})),
            Some(&s),
            &[("if-match", &etag)],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(app.get(POSTS, Some(&s)).await.body["total"], 3);

    // A delete does.
    let etag = app.etag(&format!("{POSTS}/{}", ids[1]), &s).await;
    let r = app
        .send(Method::DELETE, &format!("{POSTS}/{}", ids[1]), None, Some(&s), &[("if-match", &etag)])
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(app.get(POSTS, Some(&s)).await.body["total"], 2);

    // The same holds on the REST surface (its own cache, same contract).
    let r = app.post(REST_POSTS, json!({"title": "rest", "content": "c"}), Some(&s)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(app.get(REST_POSTS, Some(&s)).await.body["count"], 3);
    let id = r.body["id"].as_i64().unwrap();
    let etag = app.etag(&format!("{REST_POSTS}/{id}"), &s).await;
    let r =
        app.send(Method::DELETE, &format!("{REST_POSTS}/{id}"), None, Some(&s), &[("if-match", &etag)]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(app.get(REST_POSTS, Some(&s)).await.body["count"], 2);
}

/// The cache key must separate every pair of distinct counted sets. A key that
/// mixed two of them would serve one set's total for the other.
#[tokio::test]
async fn count_cache_keys_never_mix_counted_sets() {
    let app = TestApp::new().await;
    let s = app.login().await;

    // Filters separate: three published, two draft.
    for published in [true, true, true, false, false] {
        let r = app
            .send(
                Method::POST,
                POSTS,
                Some(json!({"title": "t", "content": "c", "published": published})),
                Some(&s),
                &[],
            )
            .await;
        assert_eq!(r.status, StatusCode::CREATED);
    }
    let published = app.get(&format!("{POSTS}?filter.published=true"), Some(&s)).await;
    assert_eq!(published.body["total"], 3);
    let draft = app.get(&format!("{POSTS}?filter.published=false"), Some(&s)).await;
    assert_eq!(draft.body["total"], 2, "a filter never inherits another filter's total");

    // Parameter order cannot split (or merge) the cache: the key sorts filter
    // fingerprints, so both orderings are the same counted set.
    let a = app.get(&format!("{POSTS}?filter.published=true&sort=title"), Some(&s)).await;
    let b = app.get(&format!("{POSTS}?sort=title&filter.published=true"), Some(&s)).await;
    assert_eq!((a.body["total"].as_u64(), b.body["total"].as_u64()), (Some(3), Some(3)));

    // A search term is part of the key, whatever characters it contains: the
    // key parts are length-prefixed, so `a:b` cannot collide with a shorter
    // term plus a separator.
    let r = app.post(POSTS, valid("a:b"), Some(&s)).await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(app.get(&format!("{POSTS}?q=a%3Ab"), Some(&s)).await.body["total"], 1);
    assert_eq!(app.get(&format!("{POSTS}?q=nonexistent-term"), Some(&s)).await.body["total"], 0);
    assert_eq!(app.get(&format!("{POSTS}?q=a%3Ab"), Some(&s)).await.body["total"], 1, "still exact");

    // Caller identity separates: carol owns two notes, dave owns one. If the
    // key dropped the identity, dave (or the superuser) would see carol's
    // total — and vice versa.
    let admin = app.login().await;
    let carol = app.restricted_session("carol").await;
    let dave = app.restricted_session("dave").await;
    grant_notes(&app, &["carol", "dave"]).await;
    let carol_id = app.user_id("carol").await;
    let dave_id = app.user_id("dave").await;
    for body in ["carol 1", "carol 2"] {
        let r = app.post(NOTES, json!({"owner_id": carol_id, "body": body}), Some(&carol)).await;
        assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    }
    let r = app.post(NOTES, json!({"owner_id": dave_id, "body": "dave 1"}), Some(&dave)).await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(app.get(NOTES, Some(&carol)).await.body["total"], 2);
    assert_eq!(app.get(NOTES, Some(&dave)).await.body["total"], 1);
    assert_eq!(app.get(NOTES, Some(&admin)).await.body["total"], 3);
    // Interleaved again: no entry survives the swap.
    assert_eq!(app.get(NOTES, Some(&dave)).await.body["total"], 1);
    assert_eq!(app.get(NOTES, Some(&carol)).await.body["total"], 2);

    // The REST surface separates identities the same way (owner-scoped notes;
    // its envelope names the total `count`).
    let r = app.post(REST_NOTES, json!({"owner_id": carol_id, "body": "carol rest"}), Some(&carol)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let r = app.post(REST_NOTES, json!({"owner_id": dave_id, "body": "dave rest"}), Some(&dave)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(app.get(REST_NOTES, Some(&carol)).await.body["count"], 3);
    assert_eq!(app.get(REST_NOTES, Some(&dave)).await.body["count"], 2);
}

/// FTS relevance ranks search results (both backends), ranking is a list-only
/// concern, and an explicit sort always wins.
#[tokio::test]
async fn fts_search_ranks_by_relevance_and_an_explicit_sort_wins() {
    let app = TestApp::new().await;
    let s = app.login().await;

    // Same token count, different term frequency: bm25 / ts_rank must order the
    // double occurrence first on both SQLite and PostgreSQL.
    let heavy = app.post(POSTS, valid("zebra zebra alpha beta gamma"), Some(&s)).await;
    assert_eq!(heavy.status, StatusCode::CREATED, "{:?}", heavy.body);
    let light = app.post(POSTS, valid("zebra alpha beta gamma delta"), Some(&s)).await;
    assert_eq!(light.status, StatusCode::CREATED);
    let none = app.post(POSTS, valid("other stuff goes here"), Some(&s)).await;
    assert_eq!(none.status, StatusCode::CREATED);

    // Ranked list: heavy first, light second, non-match absent.
    let r = app.get(&format!("{POSTS}?q=zebra"), Some(&s)).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["total"], 2);
    let titles: Vec<_> = r.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["title"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(titles, ["zebra zebra alpha beta gamma", "zebra alpha beta gamma delta"]);

    // An explicit sort wins over ranking: title order is the reverse.
    let r = app.get(&format!("{POSTS}?q=zebra&sort=title"), Some(&s)).await;
    assert_eq!(r.status, StatusCode::OK);
    let titles: Vec<_> = r.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["title"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(titles, ["zebra alpha beta gamma delta", "zebra zebra alpha beta gamma"]);

    // Ranking is list-only: the export keeps the deterministic (newest-first)
    // order even for a search.
    let r = app.get("/admin/api/models/posts/export?q=zebra", Some(&s)).await;
    assert_eq!(r.status, StatusCode::OK);
    let csv = r.body.as_str().expect("CSV body");
    let rows: Vec<&str> = csv.lines().skip(1).collect();
    assert_eq!(rows.len(), 2);
    let ids: Vec<&str> = rows.iter().map(|row| row.split(',').next().unwrap()).collect();
    let heavy_id = heavy.body["id"].as_i64().unwrap().to_string();
    let light_id = light.body["id"].as_i64().unwrap().to_string();
    assert_eq!(
        ids,
        vec![light_id.as_str(), heavy_id.as_str()],
        "export order is the query order, not relevance"
    );

    // Hostile search input cannot inject FTS or SQL syntax: the term is bound
    // as a parameter and quoted as one phrase, so these are ordinary searches.
    for q in ["\"", "\"\" OR \"\"", "NEAR(zebra beta)", "zebra*", "a:b"] {
        let r = app.get(&format!("{POSTS}?q={}", urlencoding(q)), Some(&s)).await;
        assert_eq!(r.status, StatusCode::OK, "q={q}: {:?}", r.body);
        assert!(r.body["results"].is_array());
    }
}

fn urlencoding(raw: &str) -> String {
    raw.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}
