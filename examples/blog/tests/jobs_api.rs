//! The read-only jobs dashboard API (`/admin/api/jobs`, ADR-0023, M4-22) against a real Redis and real workers.
//! Needs `CARAVEL_TEST_REDIS_URL`; skipped with a message otherwise.

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use blog::{Blog, jobs::PostDigest};
use caravel_admin::AdminConfig;
use caravel_cli::{Project, TaskContext, WorkerRuntime};
use caravel_tasks::apalis::prelude::*;
use common::TestApp;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Boom {
    secret_payload: String,
}

async fn boom(_job: Boom) -> Result<(), BoxDynError> {
    Err(format!("exploded: {}", "x".repeat(1000)).into())
}

fn namespace(label: &str) -> String {
    format!("caravel-test:{label}:{}:{}", std::process::id(), caravel_admin::auth::now())
}

async fn eventually<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !check().await {
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn dashboard_shows_runs_and_is_superuser_only() {
    let Some(url) = std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty()) else {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_URL to run the background-job tests");
        return;
    };
    let ns = namespace("jobs-api");
    let app = TestApp::with_config(AdminConfig {
        redis_url: Some(url.clone()),
        queue_namespace: ns.clone(),
        ..Default::default()
    })
    .await;
    let admin = app.login().await;
    let ctx = TaskContext::new(app.db.clone(), url).with_namespace(ns.clone());

    // Before any worker registers there are no queues.
    let r = app.get("/admin/api/jobs", Some(&admin)).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["queues"], serde_json::json!([]));
    // The blog declares one schedule; the dashboard shows it with a future next tick.
    assert_eq!(r.body["schedules"][0]["name"], "post-digest");
    assert!(r.body["schedules"][0]["next_run"].as_i64().unwrap() > caravel_admin::auth::now());

    // Real workers: the blog's own (PostDigest) plus one that always fails.
    let (stop, shutdown) = watch::channel(false);
    let rt = WorkerRuntime { ctx: ctx.clone(), maintenance: Default::default(), schedules: vec![], shutdown };
    let workers = tokio::spawn(<Blog as Project>::run_workers(rt));
    let boom_worker = WorkerBuilder::new(format!("boom-{}", std::process::id()))
        .backend(ctx.queue::<Boom>().await.unwrap())
        .build(boom);
    let mut stop_boom = stop.subscribe();
    let boom_worker = tokio::spawn(async move {
        let signal = async move {
            let _ = stop_boom.wait_for(|s| *s).await;
            Ok::<(), std::io::Error>(())
        };
        boom_worker.run_until(signal).await
    });

    ctx.enqueue(PostDigest { requested_by: "dashboard-test".into() }).await.unwrap();
    ctx.enqueue(Boom { secret_payload: "TOP-SECRET-PAYLOAD".into() }).await.unwrap();

    let digest_queue = format!("{ns}:{}", std::any::type_name::<PostDigest>());
    let boom_queue = format!("{ns}:{}", std::any::type_name::<Boom>());

    eventually("the digest run to finish", || async {
        let r = app.get("/admin/api/jobs", Some(&admin)).await;
        r.body["queues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q["name"] == digest_queue.as_str() && q["done"].as_u64() == Some(1))
    })
    .await;

    let r = app.get("/admin/api/jobs", Some(&admin)).await;
    let queue =
        r.body["queues"].as_array().unwrap().iter().find(|q| q["name"] == digest_queue.as_str()).unwrap();
    assert_eq!(queue["failed"], 0);
    assert!(!queue["workers"].as_array().unwrap().is_empty());
    // Only this namespace's queues are listed.
    assert!(
        r.body["queues"]
            .as_array()
            .unwrap()
            .iter()
            .all(|q| q["name"].as_str().unwrap().starts_with(&format!("{ns}:")))
    );

    let uri = format!("/admin/api/jobs/runs?queue={digest_queue}&status=done");
    let r = app.get(&uri, Some(&admin)).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    let run = &r.body["runs"][0];
    assert_eq!(run["status"], "Done");
    assert_eq!(run["error"], serde_json::Value::Null);
    assert!(run["enqueued_at"].as_i64().is_some(), "enqueue stamps enqueued_at: {run}");
    assert!(run["duration_secs"].as_i64().is_some_and(|d| d >= 0), "{run}");
    assert!(!r.body.to_string().contains("dashboard-test"), "payloads are never returned: {}", r.body);

    // A failing job shows its (truncated) error and never its payload.
    let retry_uri = format!("/admin/api/jobs/runs?queue={boom_queue}&status=retrying");
    eventually("the failing run to be scheduled for retry", || async {
        let r = app.get(&retry_uri, Some(&admin)).await;
        r.status == StatusCode::OK && r.body["runs"][0]["error"].is_string()
    })
    .await;
    let r = app.get(&retry_uri, Some(&admin)).await;
    let error = r.body["runs"][0]["error"].as_str().unwrap();
    assert!(error.starts_with("exploded: "), "{error}");
    assert!(error.chars().count() <= 300, "error text is truncated");
    assert!(!r.body.to_string().contains("TOP-SECRET-PAYLOAD"), "{}", r.body);

    // 401 / 403 / 404 matrix and hostile input.
    for uri in ["/admin/api/jobs", uri.as_str()] {
        assert_eq!(app.get(uri, None).await.status, StatusCode::UNAUTHORIZED, "{uri}");
    }
    let plain = app.restricted_session("plain").await;
    for uri in ["/admin/api/jobs", uri.as_str()] {
        assert_eq!(app.get(uri, Some(&plain)).await.status, StatusCode::FORBIDDEN, "{uri}");
    }
    for hostile in [
        "core:apalis:queues:list".to_owned(),
        format!("{ns}:nope"),
        format!("{digest_queue}:meta"),
        "other-app:x".to_owned(),
        String::new(),
    ] {
        let uri = format!("/admin/api/jobs/runs?queue={}", hostile.replace(':', "%3A"));
        assert_eq!(app.get(&uri, Some(&admin)).await.status, StatusCode::NOT_FOUND, "{hostile:?}");
    }
    for bad in ["page=0", "page=101", "page=99999999999999999999", "page=-1", "status=bogus"] {
        let uri = format!("/admin/api/jobs/runs?queue={digest_queue}&{bad}");
        let status = app.get(&uri, Some(&admin)).await.status;
        assert!(
            status == StatusCode::BAD_REQUEST || status == StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}: {status}"
        );
    }
    // The dashboard is read-only: no mutating verbs exist.
    let r = app.post("/admin/api/jobs", serde_json::json!({}), Some(&admin)).await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);

    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(15), workers).await.expect("workers stop").unwrap().unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(15), boom_worker).await;
}

#[tokio::test]
async fn without_redis_the_dashboard_does_not_exist() {
    let app = TestApp::new().await;
    let admin = app.login().await;
    // No Redis, no routes: the request falls through to the UI's catch-all, which serves HTML, not the API.
    let r = app.get("/admin/api/jobs", Some(&admin)).await;
    assert!(r.body.get("queues").is_none(), "{:?}", r.body);
    assert_eq!(app.get("/admin/api/jobs/runs?queue=x", Some(&admin)).await.body.get("runs"), None);
}
