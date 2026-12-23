//! Shared login rate limiting through Redis. Needs `CARAVEL_TEST_REDIS_URL`; skipped (with a message) without it.

mod common;

use axum::http::StatusCode;
use caravel_admin::AdminConfig;
use caravel_http::random_token;
use common::{PASSWORD, TestApp};

fn redis_url() -> Option<String> {
    let url = std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty());
    if url.is_none() {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_URL to run the Redis tests");
    }
    url
}

fn config(url: &str, prefix: &str) -> AdminConfig {
    // `AdminConfig` is `#[non_exhaustive]`: build it from `Default` and set the fields.
    let mut config = AdminConfig::default();
    config.redis_url = Some(url.to_owned());
    config.redis_prefix = prefix.to_owned();
    config.login_attempts_per_user = 3;
    config.login_attempts_per_ip = 1000;
    config
}

#[tokio::test]
async fn login_limits_are_shared_between_instances() {
    let Some(url) = redis_url() else { return };
    let prefix = format!("caravel-test:{}", &random_token()[..12]);
    // Two instances: separate routers and separate databases, one Redis.
    let a = TestApp::with_config(config(&url, &prefix)).await;
    let b = TestApp::with_config(config(&url, &prefix)).await;

    for i in 0..3 {
        let r = a.login_as("admin", "wrong password!!", &format!("10.5.0.{i}:1")).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "attempt {i} on instance A");
    }
    // Instance B never saw those attempts itself, yet refuses: even the correct password.
    let r = b.login_as("admin", PASSWORD, "10.5.1.1:1").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{:?}", r.body);
    assert!(r.headers.contains_key("retry-after"));
}

#[tokio::test]
async fn without_redis_each_instance_keeps_its_own_budget() {
    // The documented limitation that Redis exists to remove.
    let mut cfg = AdminConfig::default();
    cfg.login_attempts_per_user = 3;
    let a = TestApp::with_config(cfg.clone()).await;
    let b = TestApp::with_config(cfg).await;
    for i in 0..3 {
        a.login_as("admin", "wrong password!!", &format!("10.6.0.{i}:1")).await;
    }
    assert_eq!(a.login_as("admin", PASSWORD, "10.6.9.9:1").await.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(b.login_as("admin", PASSWORD, "10.6.9.9:1").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_successful_login_resets_the_shared_user_budget() {
    let Some(url) = redis_url() else { return };
    let prefix = format!("caravel-test:{}", &random_token()[..12]);
    let a = TestApp::with_config(config(&url, &prefix)).await;
    for i in 0..2 {
        a.login_as("admin", "wrong password!!", &format!("10.7.0.{i}:1")).await;
    }
    assert_eq!(a.login_as("admin", PASSWORD, "10.7.1.1:1").await.status, StatusCode::OK);
    // Budget was reset by the success, so three more failures are tolerated before the next block.
    for i in 0..3 {
        assert_eq!(
            a.login_as("admin", "wrong password!!", &format!("10.7.2.{i}:1")).await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(a.login_as("admin", PASSWORD, "10.7.3.1:1").await.status, StatusCode::TOO_MANY_REQUESTS);
}
