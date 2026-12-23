//! TLS (`rediss://`) Redis support. Mirrors the plaintext tests in `redis.rs` against a TLS
//! Redis: needs `CARAVEL_TEST_REDIS_TLS_URL` (a `rediss://…` URL); skipped with a message without it.
//! A self-signed server certificate is trusted by pointing `SSL_CERT_FILE` at it — the native-certs
//! loader honours that variable on every platform, so no system trust store is touched.

mod common;

use axum::http::StatusCode;
use caravel_admin::AdminConfig;
use caravel_http::random_token;
use common::{PASSWORD, TestApp};

fn tls_url() -> Option<String> {
    let url = std::env::var("CARAVEL_TEST_REDIS_TLS_URL").ok().filter(|u| !u.is_empty());
    if url.is_none() {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_TLS_URL to run the rediss:// tests");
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
async fn login_limits_are_shared_between_instances_over_tls() {
    let Some(url) = tls_url() else { return };
    let prefix = format!("caravel-test:{}", &random_token()[..12]);
    // Two instances: separate routers and separate databases, one Redis. The budget is shared only
    // if the TLS transport actually carries the limiter's scripts.
    let a = TestApp::with_config(config(&url, &prefix)).await;
    let b = TestApp::with_config(config(&url, &prefix)).await;

    for i in 0..3 {
        let r = a.login_as("admin", "wrong password!!", &format!("10.9.0.{i}:1")).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "attempt {i} on instance A");
    }
    // Instance B never saw those attempts itself, yet refuses: even the correct password.
    let r = b.login_as("admin", PASSWORD, "10.9.1.1:1").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{:?}", r.body);
    assert!(r.headers.contains_key("retry-after"));
}

#[tokio::test]
async fn a_tls_client_does_not_silently_downgrade_to_a_plaintext_server() {
    let Some(_tls) = tls_url() else { return };
    let Some(plain) = std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty()) else {
        eprintln!(
            "SKIPPED: set CARAVEL_TEST_REDIS_URL (plaintext) alongside the TLS URL for the downgrade test"
        );
        return;
    };
    // `rediss://` aimed at the plaintext port: the TLS handshake cannot succeed, so the limiter
    // must degrade to its documented per-process fallback — never a silent plaintext connection,
    // never a lockout. (The plaintext URL always names the plaintext service, so the scheme swap
    // here is the whole hostile input.)
    let mismatch = format!("rediss://{}", plain.trim_start_matches("redis://"));
    assert_ne!(mismatch, plain, "the plaintext URL must name a different scheme to be a hostile input");

    let prefix = format!("caravel-test:{}", &random_token()[..12]);
    let a = TestApp::with_config(config(&mismatch, &prefix)).await;
    let b = TestApp::with_config(config(&mismatch, &prefix)).await;

    // Instance A still bounds guessing through its own per-process fallback...
    for i in 0..3 {
        assert_eq!(
            a.login_as("admin", "wrong password!!", &format!("10.10.0.{i}:1")).await.status,
            StatusCode::UNAUTHORIZED,
            "attempt {i}"
        );
    }
    assert_eq!(a.login_as("admin", PASSWORD, "10.10.0.9:1").await.status, StatusCode::TOO_MANY_REQUESTS);
    // ...but the budget is *not* shared: instance B kept its own, so the correct password works.
    // Had the TLS client silently downgraded to plaintext, B would have answered 429 here.
    assert_eq!(b.login_as("admin", PASSWORD, "10.10.1.1:1").await.status, StatusCode::OK);
}
