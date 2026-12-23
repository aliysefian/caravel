//! The jobs dashboard API (`/admin/api/jobs`, ADR-0023, M4-22) against a real Redis and real workers.
//! Needs `CARAVEL_TEST_REDIS_URL`; skipped with a message otherwise.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use blog::{Blog, jobs::PostDigest};
use caravel_admin::{AdminConfig, auth};
use caravel_cli::{Project, TaskContext, WorkerRuntime};
use caravel_tasks::apalis::prelude::*;
use caravel_tasks::jobs::MUTATIONS_PER_WINDOW;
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

/// Percent-encode everything that cannot appear raw in a request URI (a space, for one). The
/// server percent-decodes query parameters again, so this only makes the request well-formed —
/// the handler still has to reject the value through its own allowlist.
fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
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

/// DELETE against the runs endpoint with an optional `If-Match` header. A closure returning a
/// future that borrows its arguments cannot be written, so this is a macro. It awaits internally.
/// The binding of `$if_match` keeps a temporary `String` (callers pass `&format!(…)`) alive for
/// the whole block; as an `if let` scrutinee it would be dropped a statement too early.
macro_rules! delete_run {
    ($app:expr, $uri:expr, $session:expr, $if_match:expr) => {{
        let if_match: Option<&str> = $if_match;
        let mut extra: Vec<(&str, &str)> = Vec::new();
        if let Some(tag) = if_match {
            extra.push(("if-match", tag));
        }
        $app.send(Method::DELETE, $uri, None, $session, &extra).await
    }};
}

#[tokio::test]
async fn dashboard_shows_runs_and_is_superuser_only() {
    let Some(url) = std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty()) else {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_URL to run the background-job tests");
        return;
    };
    let ns = namespace("jobs-api");
    // `AdminConfig` is `#[non_exhaustive]`: build it from `Default` and set the fields.
    let mut config = AdminConfig::default();
    config.redis_url = Some(url.clone());
    // A private limiter namespace (the pattern redis.rs uses): the login and mutation
    // budgets are keyed by prefix, so a test must never inherit one spent by an
    // earlier run against the same Redis.
    config.redis_prefix = ns.clone();
    config.queue_namespace = ns.clone();
    let app = TestApp::with_config(config).await;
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

    // A failing job shows its (truncated) error and never its payload. While the worker retries
    // it, the run waits in the scheduled set — i.e. it is pending.
    let retry_uri = format!("/admin/api/jobs/runs?queue={boom_queue}&status=pending");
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
    // The overview route itself accepts GET only.
    let r = app.post("/admin/api/jobs", serde_json::json!({}), Some(&admin)).await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);

    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(15), workers).await.expect("workers stop").unwrap().unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(15), boom_worker).await;
}

/// The mutation endpoints' guard matrix (401/403/400/404/412/428), the cancel → retry state
/// machine, and the audit rows they write. A worker is started only long enough to register its
/// queue, then stopped: the registry entry persists, so the queue stays listed while enqueued
/// runs stay pending (nothing consumes them). apalis never deregisters a worker, which makes
/// this deterministic rather than racy.
#[tokio::test]
async fn mutations_are_guarded_and_versioned() {
    let Some(url) = std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty()) else {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_URL to run the background-job tests");
        return;
    };
    let ns = namespace("jobs-mut");
    // `AdminConfig` is `#[non_exhaustive]`: build it from `Default` and set the fields.
    let mut config = AdminConfig::default();
    config.redis_url = Some(url.clone());
    // A private limiter namespace (the pattern redis.rs uses): the login and mutation
    // budgets are keyed by prefix, so a test must never inherit one spent by an
    // earlier run against the same Redis.
    config.redis_prefix = ns.clone();
    config.queue_namespace = ns.clone();
    let app = TestApp::with_config(config).await;
    let admin = app.login().await;
    let ctx = TaskContext::new(app.db.clone(), url).with_namespace(ns.clone());

    let boom_queue = format!("{ns}:{}", std::any::type_name::<Boom>());
    let boom_worker = WorkerBuilder::new(format!("boom-{}", std::process::id()))
        .backend(ctx.queue::<Boom>().await.unwrap())
        .build(boom);
    let (stop, _shutdown) = watch::channel(false);
    let mut stop_boom = stop.subscribe();
    let boom_handle = tokio::spawn(async move {
        let signal = async move {
            let _ = stop_boom.wait_for(|s| *s).await;
            Ok::<(), std::io::Error>(())
        };
        boom_worker.run_until(signal).await
    });

    // The queue is listed once the worker has registered, and stays listed after it stops.
    eventually("the boom queue to register a worker", || async {
        let r = app.get("/admin/api/jobs", Some(&admin)).await;
        r.body["queues"].as_array().is_some_and(|qs| qs.iter().any(|q| q["name"] == boom_queue.as_str()))
    })
    .await;
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(15), boom_handle)
        .await
        .expect("boom worker stops")
        .unwrap()
        .unwrap();

    // With no worker around, the run stays pending.
    ctx.enqueue(Boom { secret_payload: "mutate-me".into() }).await.unwrap();
    let pending_uri = format!("/admin/api/jobs/runs?queue={boom_queue}&status=pending");
    eventually("the run to be pending", || async {
        let r = app.get(&pending_uri, Some(&admin)).await;
        r.status == StatusCode::OK && r.body["runs"].as_array().is_some_and(|runs| runs.len() == 1)
    })
    .await;

    let retry_uri = "/admin/api/jobs/retry";
    let retry_body = |queue: &str, task_id: &str| serde_json::json!({"queue": queue, "task_id": task_id});
    let runs_uri = |queue: &str, task_id: &str| {
        format!("/admin/api/jobs/runs?queue={queue}&task_id={}", pct_encode(task_id))
    };

    // 401 without a session, 403 for non-superusers: the guard runs before anything else.
    assert_eq!(
        app.send(Method::POST, retry_uri, Some(retry_body(&boom_queue, "x")), None, &[]).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(delete_run!(&app, &runs_uri(&boom_queue, "x"), None, None).status, StatusCode::UNAUTHORIZED);
    let plain = app.restricted_session("plain").await;
    assert_eq!(
        app.send(Method::POST, retry_uri, Some(retry_body(&boom_queue, "x")), Some(&plain), &[]).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        delete_run!(&app, &runs_uri(&boom_queue, "x"), Some(&plain), None).status,
        StatusCode::FORBIDDEN
    );

    // 428 without If-Match, on both endpoints.
    assert_eq!(
        app.send(Method::POST, retry_uri, Some(retry_body(&boom_queue, "x")), Some(&admin), &[]).await.status,
        StatusCode::PRECONDITION_REQUIRED
    );
    assert_eq!(
        delete_run!(&app, &runs_uri(&boom_queue, "x"), Some(&admin), None).status,
        StatusCode::PRECONDITION_REQUIRED
    );

    // 400 for a malformed If-Match (the admin's rules require a quoted tag) …
    assert_eq!(
        app.send(
            Method::POST,
            retry_uri,
            Some(retry_body(&boom_queue, "x")),
            Some(&admin),
            &[("if-match", "deadbeef")]
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    // … and for a task id that could name another Redis key or a glob pattern.
    for bad in ["", &"a".repeat(65), "has:colon", "has space", "has*glob", "has?question"] {
        assert_eq!(
            app.send(
                Method::POST,
                retry_uri,
                Some(retry_body(&boom_queue, bad)),
                Some(&admin),
                &[("if-match", "\"00\"")]
            )
            .await
            .status,
            StatusCode::BAD_REQUEST,
            "task_id {bad:?}"
        );
        assert_eq!(
            delete_run!(&app, &runs_uri(&boom_queue, bad), Some(&admin), Some("\"00\"")).status,
            StatusCode::BAD_REQUEST,
            "task_id {bad:?}"
        );
    }

    // 404 for a queue this application never registered, and for an unknown run of a real queue.
    assert_eq!(
        app.send(
            Method::POST,
            retry_uri,
            Some(retry_body("no-such-queue", "valid-id")),
            Some(&admin),
            &[("if-match", "\"00\"")]
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        delete_run!(&app, &runs_uri("no-such-queue", "valid-id"), Some(&admin), None).status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.send(
            Method::POST,
            retry_uri,
            Some(retry_body(&boom_queue, "no-such-run")),
            Some(&admin),
            &[("if-match", "\"00\"")]
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        delete_run!(&app, &runs_uri(&boom_queue, "no-such-run"), Some(&admin), Some("\"00\"")).status,
        StatusCode::NOT_FOUND
    );

    // The state machine: cancel a pending run, retry it from the dead set.
    let r = app.get(&pending_uri, Some(&admin)).await;
    let run = &r.body["runs"][0];
    let task_id = run["id"].as_str().expect("run id");
    let version = run["version"].as_str().expect("version token");
    assert!(version.bytes().all(|b| b.is_ascii_hexdigit()), "the version token is hex: {version}");
    let cancel_uri = runs_uri(&boom_queue, task_id);
    // Named bindings: a `format!` temporary inside `Some(&format!(…))` would be dropped before
    // the awaited request borrows it (temporary lifetime extension does not run through calls).
    let fresh_tag = format!("\"{version}\"");

    assert_eq!(delete_run!(&app, &cancel_uri, Some(&admin), Some(&fresh_tag)).status, StatusCode::OK);
    let r = app.get("/admin/api/jobs", Some(&admin)).await;
    let q = r.body["queues"].as_array().unwrap().iter().find(|q| q["name"] == boom_queue.as_str()).unwrap();
    assert_eq!(q["pending"], 0, "a cancelled run leaves the pending count");
    assert_eq!(q["failed"], 1, "a cancelled run is filed with the dead ones");

    // A stale version is refused …
    assert_eq!(
        delete_run!(&app, &cancel_uri, Some(&admin), Some(&fresh_tag)).status,
        StatusCode::PRECONDITION_FAILED,
        "stale version"
    );
    // … and so is cancelling the same run twice, even with its current version.
    let failed_uri = format!("/admin/api/jobs/runs?queue={boom_queue}&status=failed");
    let r = app.get(&failed_uri, Some(&admin)).await;
    let killed = &r.body["runs"][0];
    assert_eq!(killed["status"], "Killed");
    let killed_version = killed["version"].as_str().expect("version of the killed run");
    assert_ne!(killed_version, version, "cancelling changed the run's state");
    let killed_tag = format!("\"{killed_version}\"");
    assert_eq!(
        delete_run!(&app, &cancel_uri, Some(&admin), Some(&killed_tag)).status,
        StatusCode::PRECONDITION_FAILED,
        "a dead run is not pending or scheduled"
    );

    // Retry revives the run from the dead set; retrying it again is then a state conflict.
    assert_eq!(
        app.send(
            Method::POST,
            retry_uri,
            Some(retry_body(&boom_queue, task_id)),
            Some(&admin),
            &[("if-match", &killed_tag)]
        )
        .await
        .status,
        StatusCode::OK
    );
    eventually("the retried run to be pending again", || async {
        let r = app.get(&pending_uri, Some(&admin)).await;
        r.body["runs"].as_array().is_some_and(|runs| runs.len() == 1)
    })
    .await;
    let r = app.get(&pending_uri, Some(&admin)).await;
    let pending_version = r.body["runs"][0]["version"].as_str().expect("version of the pending run");
    assert_eq!(
        app.send(
            Method::POST,
            retry_uri,
            Some(retry_body(&boom_queue, task_id)),
            Some(&admin),
            &[("if-match", &format!("\"{pending_version}\""))]
        )
        .await
        .status,
        StatusCode::PRECONDITION_FAILED,
        "only dead runs can be retried"
    );

    // Each successful mutation wrote exactly one audit row.
    let r = app.get("/admin/api/audit?per_page=100", Some(&admin)).await;
    let rows = r.body["results"].as_array().expect("audit rows");
    let cancels: Vec<_> = rows.iter().filter(|e| e["event"] == "job_cancel").collect();
    let retries: Vec<_> = rows.iter().filter(|e| e["event"] == "job_retry").collect();
    assert_eq!(cancels.len(), 1, "one audit row per cancelled run: {:?}", r.body);
    assert_eq!(retries.len(), 1, "one audit row per retried run: {:?}", r.body);
    assert_eq!(cancels[0]["detail"]["queue"], boom_queue.as_str());
    assert_eq!(cancels[0]["detail"]["task_id"], task_id);
    assert_eq!(retries[0]["detail"]["queue"], boom_queue.as_str());
    assert_eq!(retries[0]["detail"]["task_id"], task_id);
}

/// The mutation budget is per user: one superuser exhausting it does not lock out another.
#[tokio::test]
async fn mutations_are_rate_limited_per_user() {
    let Some(url) = std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty()) else {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_URL to run the background-job tests");
        return;
    };
    let ns = namespace("jobs-rate");
    // `AdminConfig` is `#[non_exhaustive]`: build it from `Default` and set the fields.
    let mut config = AdminConfig::default();
    config.redis_url = Some(url.clone());
    // A private limiter namespace (the pattern redis.rs uses): the login and mutation
    // budgets are keyed by prefix, so a test must never inherit one spent by an
    // earlier run against the same Redis.
    config.redis_prefix = ns.clone();
    config.queue_namespace = ns.clone();
    let app = TestApp::with_config(config).await;
    let admin = app.login().await;

    // No worker ever registers a queue in this namespace, so every request is refused with 404 —
    // but a refused attempt still spends the caller's mutation budget.
    let uri = format!("/admin/api/jobs/runs?queue={ns}:nope&task_id=valid-id");
    for i in 0..MUTATIONS_PER_WINDOW {
        let r = app.send(Method::DELETE, &uri, None, Some(&admin), &[]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "request {i}: {:?}", r.body);
    }
    let r = app.send(Method::DELETE, &uri, None, Some(&admin), &[]).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{:?}", r.body);
    assert!(r.headers.get(axum::http::header::RETRY_AFTER).is_some(), "Retry-After is set");
    // The budget is shared with the retry endpoint …
    let r = app
        .send(
            Method::POST,
            "/admin/api/jobs/retry",
            Some(serde_json::json!({"queue": "nope", "task_id": "valid-id"})),
            Some(&admin),
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    // … and per user: a second superuser still has their own.
    auth::create_user(&app.db, "admin2", common::PASSWORD, true, true).await.unwrap();
    let admin2 = app.session_for("admin2").await;
    let r = app.send(Method::DELETE, &uri, None, Some(&admin2), &[]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "a second user has their own budget");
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
