//! Redis-backed rate limiter, against a real Redis. Set `CARAVEL_TEST_REDIS_URL`
//! (e.g. `redis://127.0.0.1:6379/0`); without it these tests are skipped with a message.

mod common;

use std::sync::Arc;
use std::time::Duration;

use caravel_http::{RateLimit, RedisRateLimiter, random_token};

fn redis_url() -> Option<String> {
    let url = std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty());
    if url.is_none() {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_URL to run the Redis tests");
    }
    url
}

/// A unique namespace per test so tests never see each other's keys.
fn limiter(url: &str, max: usize, window: Duration, prefix: &str) -> RedisRateLimiter {
    RedisRateLimiter::new(url, format!("caravel-test:{}:{prefix}", &random_token()[..12]), max, window)
        .unwrap()
}

#[tokio::test]
async fn blocks_after_the_budget_and_keys_are_independent() {
    let Some(url) = redis_url() else { return };
    let rl = limiter(&url, 3, Duration::from_secs(60), "basic");
    for _ in 0..3 {
        assert!(rl.check("alice").await.is_ok());
    }
    let retry = rl.check("alice").await.unwrap_err();
    assert!(retry >= Duration::from_secs(1) && retry <= Duration::from_secs(60), "{retry:?}");
    assert!(rl.check("bob").await.is_ok(), "other keys are unaffected");
    rl.reset("alice").await;
    assert!(rl.check("alice").await.is_ok(), "reset clears the budget");
}

#[tokio::test]
async fn two_instances_share_one_budget() {
    let Some(url) = redis_url() else { return };
    // Same namespace, two independent limiter objects: this is what two application instances look like.
    let ns = format!("caravel-test:{}:shared", &random_token()[..12]);
    let a = RedisRateLimiter::new(&url, ns.clone(), 5, Duration::from_secs(60)).unwrap();
    let b = RedisRateLimiter::new(&url, ns, 5, Duration::from_secs(60)).unwrap();
    for _ in 0..3 {
        assert!(a.check("ip:1.2.3.4").await.is_ok());
    }
    for _ in 0..2 {
        assert!(b.check("ip:1.2.3.4").await.is_ok());
    }
    assert!(a.check("ip:1.2.3.4").await.is_err(), "instance A sees B's attempts");
    assert!(b.check("ip:1.2.3.4").await.is_err(), "and vice versa");
}

#[tokio::test]
async fn the_window_slides() {
    let Some(url) = redis_url() else { return };
    let rl = limiter(&url, 2, Duration::from_millis(1500), "window");
    assert!(rl.check("k").await.is_ok());
    assert!(rl.check("k").await.is_ok());
    assert!(rl.check("k").await.is_err());
    tokio::time::sleep(Duration::from_millis(1700)).await;
    assert!(rl.check("k").await.is_ok(), "attempts older than the window no longer count");
}

#[tokio::test]
async fn concurrent_attempts_across_instances_never_exceed_the_budget() {
    let Some(url) = redis_url() else { return };
    let ns = format!("caravel-test:{}:race", &random_token()[..12]);
    let limiters: Vec<Arc<RedisRateLimiter>> = (0..2)
        .map(|_| Arc::new(RedisRateLimiter::new(&url, ns.clone(), 10, Duration::from_secs(60)).unwrap()))
        .collect();
    let tasks: Vec<_> = (0..60)
        .map(|i| {
            let rl = limiters[i % 2].clone();
            tokio::spawn(async move { rl.check("victim").await.is_ok() })
        })
        .collect();
    let mut allowed = 0;
    for t in tasks {
        allowed += usize::from(t.await.unwrap());
    }
    assert_eq!(allowed, 10, "the Lua script must make check-and-record atomic");
}

#[tokio::test]
async fn keys_expire_so_redis_does_not_grow_without_bound() {
    let Some(url) = redis_url() else { return };
    let prefix = format!("caravel-test:{}:ttl", &random_token()[..12]);
    let rl = RedisRateLimiter::new(&url, prefix.clone(), 5, Duration::from_secs(30)).unwrap();
    rl.check("k").await.unwrap();
    let client = redis::Client::open(url.as_str()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    let ttl: i64 = redis::cmd("PTTL").arg(format!("{prefix}:k")).query_async(&mut conn).await.unwrap();
    assert!((1..=30_000).contains(&ttl), "PTTL = {ttl}");
}

#[tokio::test]
async fn an_unreachable_redis_degrades_to_a_per_process_limit_instead_of_failing_open_or_closed() {
    // Port 1 is never a Redis. (No env var needed: this is about the failure path.)
    let rl = RedisRateLimiter::new("redis://127.0.0.1:1/0", "caravel-test:down", 2, Duration::from_secs(60))
        .unwrap();
    assert!(rl.check("k").await.is_ok());
    assert!(rl.check("k").await.is_ok());
    assert!(rl.check("k").await.is_err(), "the fallback still enforces the budget");
    rl.reset("k").await;
    assert!(rl.check("k").await.is_ok());
}

#[test]
fn malformed_urls_are_rejected_at_construction() {
    assert!(RedisRateLimiter::new("not a url", "p", 1, Duration::from_secs(1)).is_err());
    assert!(RedisRateLimiter::new("http://example.com", "p", 1, Duration::from_secs(1)).is_err());
}

/// Redis restarts and refuses commands while it loads its data. The limiter bridges that with its per-process
/// fallback, and must return to the shared budget afterwards instead of staying there until the next deploy.
#[tokio::test]
async fn the_shared_budget_returns_after_redis_was_loading() {
    let Some(url) = redis_url() else { return };
    let target = url.trim_start_matches("redis://").split('/').next().unwrap().to_owned();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    // A database other than 0: connecting then needs a command, which a loading Redis refuses.
    let ns = format!("caravel-test:{}:loading", &random_token()[..12]);
    let new = |host: &str| {
        RedisRateLimiter::new(&format!("redis://{host}/1"), ns.clone(), 1, Duration::from_secs(60)).unwrap()
    };
    let (limiter, other_instance) = (new(&address.to_string()), new(&target));

    let server = common::proxy(listener, target.clone());
    assert!(limiter.check("before").await.is_ok());
    assert!(other_instance.check("before").await.is_err(), "shared to begin with");

    server.abort();
    let _ = server.await;
    let server = common::loading(tokio::net::TcpListener::bind(address).await.unwrap());
    for _ in 0..3 {
        let _ = limiter.check("during").await;
    }
    assert!(limiter.check("during").await.is_err(), "the fallback still bounds guessing");

    server.abort();
    let _ = server.await;
    let _server = common::proxy(tokio::net::TcpListener::bind(address).await.unwrap(), target);
    // The first attempts may still meet the refused connection.
    for i in 0..3 {
        let _ = limiter.check(&format!("retry {i}")).await;
    }
    assert!(limiter.check("after").await.is_ok());
    assert!(other_instance.check("after").await.is_err(), "the attempt was counted in Redis, not locally");
}
