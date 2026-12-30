//! The application cache: one behaviour suite run against every backend, then what is specific to typed
//! access and to Redis. Set `CARAVEL_TEST_REDIS_URL` (e.g. `redis://127.0.0.1:6379/0`), and
//! `CARAVEL_TEST_REDIS_TLS_URL` for `rediss://`; without them those tests are skipped with a message.

mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use caravel_core::RowCaller;
use caravel_http::cache::{Cache, CacheError, CacheKey, CacheTtl, JsonCache, MemoryCache, RedisCache};
use caravel_http::random_token;
use common::{loading, proxy};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::Barrier;

const MINUTE: CacheTtl = CacheTtl::secs::<60>();
const MAX_VALUE: usize = 4096;

fn redis_url() -> Option<String> {
    let url = std::env::var("CARAVEL_TEST_REDIS_URL").ok().filter(|u| !u.is_empty());
    if url.is_none() {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_URL to run the Redis tests");
    }
    url
}

fn redis_tls_url() -> Option<String> {
    let url = std::env::var("CARAVEL_TEST_REDIS_TLS_URL").ok().filter(|u| !u.is_empty());
    if url.is_none() {
        eprintln!("SKIPPED: set CARAVEL_TEST_REDIS_TLS_URL to run the rediss:// tests");
    }
    url
}

/// Unique per call, so tests and runs never see each other's entries.
fn namespace(name: &str) -> String {
    format!("test-{}-{name}", &random_token()[..12])
}

fn key(parts: &[&str]) -> CacheKey {
    CacheKey::new(parts).unwrap()
}

fn millis(ms: u64) -> CacheTtl {
    CacheTtl::new(Duration::from_millis(ms)).unwrap()
}

// ---------------------------------------------------------------------------------------------------------
// The shared suite. `open` returns a backend for a namespace, accepting values up to `MAX_VALUE` bytes.
// ---------------------------------------------------------------------------------------------------------

type Open<'a> = &'a dyn Fn(&str) -> Arc<dyn Cache>;

async fn round_trip(open: Open<'_>) {
    let cache = open(&namespace("round-trip"));
    let k = key(&["k"]);
    assert_eq!(cache.get(&k).await.unwrap(), None);
    // An empty value is a value, and any byte is allowed.
    for value in [&b"hello"[..], b"", b"\0\r\n\xff", b"1"] {
        cache.set(&k, value, MINUTE).await.unwrap();
        assert_eq!(cache.get(&k).await.unwrap().as_deref(), Some(value));
    }
}

async fn entries_expire(open: Open<'_>) {
    let cache = open(&namespace("ttl"));
    let (short, long, renewed) = (key(&["short"]), key(&["long"]), key(&["renewed"]));
    cache.set(&short, b"v", millis(400)).await.unwrap();
    cache.set(&renewed, b"old", millis(400)).await.unwrap();
    cache.set(&long, b"v", MINUTE).await.unwrap();
    cache.set(&renewed, b"new", MINUTE).await.unwrap();
    assert!(cache.get(&short).await.unwrap().is_some());
    tokio::time::sleep(Duration::from_millis(460)).await;
    assert_eq!(cache.get(&short).await.unwrap(), None, "reading must not have extended it");
    assert!(cache.get(&long).await.unwrap().is_some());
    assert_eq!(cache.get(&renewed).await.unwrap().unwrap(), b"new", "a rewrite replaces the lifetime");
}

async fn delete_removes_one_key(open: Open<'_>) {
    let cache = open(&namespace("delete"));
    cache.set(&key(&["a"]), b"1", MINUTE).await.unwrap();
    cache.set(&key(&["b"]), b"2", MINUTE).await.unwrap();
    cache.delete(&key(&["a"])).await.unwrap();
    cache.delete(&key(&["a"])).await.unwrap();
    assert_eq!(cache.get(&key(&["a"])).await.unwrap(), None);
    assert_eq!(cache.get(&key(&["b"])).await.unwrap().unwrap(), b"2");
}

async fn namespaces_are_isolated_and_clear_stays_inside(open: Open<'_>) {
    // The second name extends the first: a careless prefix match would cross over.
    let base = namespace("ns");
    let (a, b) = (open(&base), open(&format!("{base}2")));
    assert_eq!(a.namespace(), base);
    // More entries than one SCAN step.
    let keys: Vec<CacheKey> = (0..1200).map(|i| key(&["n", &i.to_string()])).collect();
    for k in &keys {
        a.set(k, b"a", MINUTE).await.unwrap();
    }
    assert_eq!(b.get(&keys[0]).await.unwrap(), None);
    b.set(&keys[0], b"b", MINUTE).await.unwrap();
    assert_eq!(a.get(&keys[0]).await.unwrap().unwrap(), b"a");

    a.clear().await.unwrap();
    for k in &keys {
        assert_eq!(a.get(k).await.unwrap(), None);
    }
    assert_eq!(b.get(&keys[0]).await.unwrap().unwrap(), b"b", "clear must not touch another namespace");
    a.clear().await.unwrap();
    b.clear().await.unwrap();
}

async fn hostile_key_parts_never_collide(open: Open<'_>) {
    let cache = open(&namespace("hostile"));
    let keys = [
        key(&["a:b", "c"]),
        key(&["a", "b:c"]),
        key(&["a", "b", "c"]),
        key(&["a"]),
        key(&["a", ""]),
        key(&["*"]),
        key(&["a\r\nFLUSHDB\r\n"]),
        key(&["a\0"]),
        key(&["1:a"]),
        key(&["é\u{202e}"]),
        key(&["../../x"]),
        CacheKey::for_caller(&RowCaller::new(false, 1, "a"), &["b"]).unwrap(),
        CacheKey::for_caller(&RowCaller::new(true, 1, "a"), &["b"]).unwrap(),
        CacheKey::for_caller(&RowCaller::anonymous(), &["b"]).unwrap(),
    ];
    for (i, k) in keys.iter().enumerate() {
        cache.set(k, i.to_string().as_bytes(), MINUTE).await.unwrap();
    }
    for (i, k) in keys.iter().enumerate() {
        assert_eq!(cache.get(k).await.unwrap().unwrap(), i.to_string().as_bytes(), "{k:?}");
    }
    cache.delete(&key(&["*"])).await.unwrap();
    assert!(cache.get(&keys[0]).await.unwrap().is_some(), "a key is never a pattern");
}

async fn oversized_values_are_refused(open: Open<'_>) {
    let cache = open(&namespace("oversized"));
    let k = key(&["k"]);
    cache.set(&k, &vec![b'x'; MAX_VALUE], MINUTE).await.unwrap();
    assert_eq!(cache.get(&k).await.unwrap().unwrap().len(), MAX_VALUE);
    let refused = cache.set(&k, &vec![b'y'; MAX_VALUE + 1], MINUTE).await;
    assert!(
        matches!(refused, Err(CacheError::ValueTooLarge { size, max }) if size == MAX_VALUE + 1 && max == MAX_VALUE),
        "{refused:?}"
    );
    // Typed: the value is computed and returned even though it cannot be stored.
    let typed = JsonCache::new(cache);
    let big = "z".repeat(MAX_VALUE);
    let got = typed.get_or_compute(&key(&["big"]), MINUTE, || async { Ok::<_, ()>(big.clone()) }).await;
    assert_eq!(got.unwrap(), big);
    assert_eq!(typed.get::<String>(&key(&["big"])).await, None);
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Post {
    id: i64,
    title: String,
}

async fn typed_values_and_wrong_types(open: Open<'_>) {
    let backend = open(&namespace("typed"));
    let cache = JsonCache::new(backend.clone());
    let k = key(&["post", "1"]);
    let post = Post { id: 1, title: "\"é\0".to_owned() };
    cache.set(&k, &post, MINUTE).await.unwrap();
    assert_eq!(cache.get::<Post>(&k).await, Some(post.clone()));

    // Another type, or bytes that are not JSON, are misses rather than errors or garbage.
    assert_eq!(cache.get::<u64>(&k).await, None);
    assert_eq!(cache.try_get::<Vec<String>>(&k).await.unwrap(), None);
    backend.set(&k, b"{\"id\":1,\"tit", MINUTE).await.unwrap();
    assert_eq!(cache.try_get::<Post>(&k).await.unwrap(), None);

    // get_or_compute replaces such an entry.
    let computed = cache.get_or_compute(&k, MINUTE, || async { Ok::<_, ()>(post.clone()) }).await.unwrap();
    assert_eq!(computed, post);
    assert_eq!(cache.get::<Post>(&k).await, Some(post));
}

async fn get_or_compute_runs_once_until_the_entry_expires(open: Open<'_>) {
    let cache = JsonCache::new(open(&namespace("compute")));
    let k = key(&["k"]);
    let runs = AtomicUsize::new(0);
    let compute = || async { Ok::<_, ()>(runs.fetch_add(1, Ordering::SeqCst)) };
    assert_eq!(cache.get_or_compute(&k, millis(400), compute).await, Ok(0));
    assert_eq!(cache.get_or_compute(&k, millis(400), compute).await, Ok(0));
    tokio::time::sleep(Duration::from_millis(460)).await;
    assert_eq!(cache.get_or_compute(&k, MINUTE, compute).await, Ok(1));
    cache.delete(&k).await.unwrap();
    assert_eq!(cache.get_or_compute(&k, MINUTE, compute).await, Ok(2));
}

async fn concurrent_callers_share_one_computation(open: Open<'_>) {
    let cache = JsonCache::new(open(&namespace("flight")));
    let runs = Arc::new(AtomicUsize::new(0));
    let tasks: Vec<_> = (0..100)
        .map(|i| {
            let (cache, runs) = (cache.clone(), runs.clone());
            tokio::spawn(async move {
                let k = key(&["k", &(i % 2).to_string()]);
                cache
                    .get_or_compute(&k, MINUTE, || async {
                        runs.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        Ok::<_, ()>(i % 2)
                    })
                    .await
            })
        })
        .collect();
    for (i, task) in tasks.into_iter().enumerate() {
        assert_eq!(task.await.unwrap(), Ok(i % 2));
    }
    assert_eq!(runs.load(Ordering::SeqCst), 2, "one computation per key");
}

macro_rules! suite {
    ($open:expr; $($test:ident),+ $(,)?) => {
        $(#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $test() {
            let Some(open) = $open else { return };
            super::$test(&open).await;
        })+
    };
    ($module:ident, $open:expr) => {
        mod $module {
            use super::*;
            suite! { $open;
                round_trip,
                entries_expire,
                delete_removes_one_key,
                namespaces_are_isolated_and_clear_stays_inside,
                hostile_key_parts_never_collide,
                oversized_values_are_refused,
                typed_values_and_wrong_types,
                get_or_compute_runs_once_until_the_entry_expires,
                concurrent_callers_share_one_computation,
            }
        }
    };
}

fn open_redis(url: String) -> impl Fn(&str) -> Arc<dyn Cache> {
    move |ns: &str| -> Arc<dyn Cache> {
        Arc::new(RedisCache::new(&url, ns).unwrap().with_max_value_bytes(MAX_VALUE))
    }
}

suite!(
    memory,
    Some(|ns: &str| -> Arc<dyn Cache> {
        Arc::new(MemoryCache::new(ns).unwrap().with_max_value_bytes(MAX_VALUE))
    })
);
suite!(redis_plain, redis_url().map(open_redis));
suite!(redis_tls, redis_tls_url().map(open_redis));

// ---------------------------------------------------------------------------------------------------------
// get_or_compute: failures, cancellation, invalidation. Independent of the backend.
// ---------------------------------------------------------------------------------------------------------

fn memory_cache() -> JsonCache {
    JsonCache::new(MemoryCache::new("t").unwrap())
}

#[tokio::test]
async fn errors_reach_the_caller_and_are_not_cached() {
    let cache = memory_cache();
    let k = key(&["k"]);
    let failed: Result<u32, &str> = cache.get_or_compute(&k, MINUTE, || async { Err("down") }).await;
    assert_eq!(failed, Err("down"));
    assert_eq!(cache.get_or_compute(&k, MINUTE, || async { Ok::<_, &str>(7) }).await, Ok(7));
}

#[tokio::test]
async fn after_an_error_the_waiting_callers_try_one_at_a_time() {
    let cache = memory_cache();
    let (running, runs) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let (cache, running, runs) = (cache.clone(), running.clone(), runs.clone());
            tokio::spawn(async move {
                cache
                    .get_or_compute(&key(&["k"]), MINUTE, || async {
                        assert_eq!(running.fetch_add(1, Ordering::SeqCst), 0, "two at once");
                        tokio::time::sleep(Duration::from_millis(5)).await;
                        running.fetch_sub(1, Ordering::SeqCst);
                        // The first three fail.
                        if runs.fetch_add(1, Ordering::SeqCst) < 3 {
                            Err("down")
                        } else {
                            Ok("up".to_owned())
                        }
                    })
                    .await
            })
        })
        .collect();
    let mut failures = 0;
    for task in tasks {
        failures += usize::from(task.await.unwrap().is_err());
    }
    assert_eq!((failures, runs.load(Ordering::SeqCst)), (3, 4));
}

#[tokio::test]
async fn a_cancelled_or_panicking_computation_does_not_wedge_the_key() {
    for panics in [false, true] {
        let cache = memory_cache();
        let k = key(&["k"]);
        let started = Arc::new(Barrier::new(2));
        let leader = tokio::spawn({
            let (cache, k, started) = (cache.clone(), k.clone(), started.clone());
            async move {
                cache
                    .get_or_compute(&k, MINUTE, || async {
                        started.wait().await;
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        assert!(!panics, "expected by this test");
                        std::future::pending::<Result<u32, ()>>().await
                    })
                    .await
            }
        });
        started.wait().await;
        let waiter = tokio::spawn({
            let (cache, k) = (cache.clone(), k.clone());
            async move { cache.get_or_compute(&k, MINUTE, || async { Ok::<_, ()>(2) }).await }
        });
        tokio::time::sleep(Duration::from_millis(40)).await;
        if !panics {
            assert!(!waiter.is_finished(), "it waits for the first computation");
            leader.abort();
        }
        assert!(leader.await.is_err());
        let value = tokio::time::timeout(Duration::from_secs(5), waiter).await.expect("wedged").unwrap();
        assert_eq!(value, Ok(2));
        assert_eq!(cache.get::<u32>(&k).await, Some(2));
    }
}

#[tokio::test]
async fn a_write_or_delete_during_a_computation_keeps_the_old_result_out() {
    for action in ["delete", "clear", "set"] {
        let cache = memory_cache();
        let k = key(&["k"]);
        let (started, resume) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
        let slow = tokio::spawn({
            let (cache, k, started, resume) = (cache.clone(), k.clone(), started.clone(), resume.clone());
            async move {
                cache
                    .get_or_compute(&k, MINUTE, || async {
                        started.wait().await; // it has read the old state...
                        resume.wait().await;
                        Ok::<_, ()>("old".to_owned())
                    })
                    .await
            }
        });
        started.wait().await;
        // ...which changes now.
        match action {
            "delete" => cache.delete(&k).await.unwrap(),
            "clear" => cache.clear().await.unwrap(),
            _ => cache.set(&k, "new", MINUTE).await.unwrap(),
        }
        // A caller arriving after the change does not join the outdated computation.
        let fresh = cache.get_or_compute(&k, MINUTE, || async { Ok::<_, ()>("new".to_owned()) });
        assert_eq!(tokio::time::timeout(Duration::from_secs(5), fresh).await.unwrap().unwrap(), "new");
        resume.wait().await;
        assert_eq!(slow.await.unwrap().unwrap(), "old");
        assert_eq!(cache.get::<String>(&k).await.as_deref(), Some("new"), "{action}");
    }
}

#[tokio::test]
async fn a_value_that_is_not_json_is_returned_uncached() {
    let cache = memory_cache();
    let k = key(&["k"]);
    // JSON object keys must be strings.
    let map = HashMap::from([((1, 2), 3)]);
    assert!(matches!(cache.set(&k, &map, MINUTE).await, Err(CacheError::Serialize(_))));
    let got = cache.get_or_compute(&k, MINUTE, || async { Ok::<_, ()>(map.clone()) }).await.unwrap();
    assert_eq!(got, map);
}

/// Fails on demand and counts reads.
struct Flaky {
    inner: MemoryCache,
    down: AtomicBool,
}

impl Flaky {
    fn check(&self) -> Result<(), CacheError> {
        if self.down.load(Ordering::SeqCst) { Err(CacheError::Backend("down".into())) } else { Ok(()) }
    }
}

#[async_trait]
impl Cache for Flaky {
    fn namespace(&self) -> &str {
        self.inner.namespace()
    }
    async fn get(&self, key: &CacheKey) -> Result<Option<Vec<u8>>, CacheError> {
        self.check()?;
        self.inner.get(key).await
    }
    async fn set(&self, key: &CacheKey, value: &[u8], ttl: CacheTtl) -> Result<(), CacheError> {
        self.check()?;
        self.inner.set(key, value, ttl).await
    }
    async fn delete(&self, key: &CacheKey) -> Result<(), CacheError> {
        self.check()?;
        self.inner.delete(key).await
    }
    async fn clear(&self) -> Result<(), CacheError> {
        self.check()?;
        self.inner.clear().await
    }
}

#[tokio::test]
async fn an_outage_is_a_miss_for_those_who_do_not_care_and_an_error_for_those_who_do() {
    let backend = Arc::new(Flaky { inner: MemoryCache::new("t").unwrap(), down: AtomicBool::new(false) });
    let cache = JsonCache::new(backend.clone());
    let k = key(&["k"]);
    cache.set(&k, &1u32, MINUTE).await.unwrap();
    backend.down.store(true, Ordering::SeqCst);

    assert_eq!(cache.get::<u32>(&k).await, None);
    assert!(matches!(cache.try_get::<u32>(&k).await, Err(CacheError::Backend(_))));
    assert!(cache.set(&k, &2u32, MINUTE).await.is_err());
    assert!(cache.delete(&k).await.is_err());
    assert!(cache.clear().await.is_err());

    // Callers waiting for the same key still share one computation, although nothing can be stored.
    let runs = Arc::new(AtomicUsize::new(0));
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let (cache, k, runs) = (cache.clone(), k.clone(), runs.clone());
            tokio::spawn(async move {
                cache
                    .get_or_compute(&k, MINUTE, || async {
                        runs.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        Ok::<_, ()>(3u32)
                    })
                    .await
            })
        })
        .collect();
    for task in tasks {
        assert_eq!(task.await.unwrap(), Ok(3));
    }
    assert_eq!(runs.load(Ordering::SeqCst), 1);

    // The documented consequence of a failed delete: the entry is served again until its lifetime ends.
    backend.down.store(false, Ordering::SeqCst);
    assert_eq!(cache.get::<u32>(&k).await, Some(1));
}

// ---------------------------------------------------------------------------------------------------------
// Redis
// ---------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn two_redis_instances_share_entries() {
    let Some(url) = redis_url() else { return };
    let ns = namespace("shared");
    let a = JsonCache::new(RedisCache::new(&url, ns.clone()).unwrap());
    let b = JsonCache::new(RedisCache::new(&url, ns).unwrap());
    let k = key(&["k"]);
    a.set(&k, "from a", MINUTE).await.unwrap();
    assert_eq!(b.get::<String>(&k).await.as_deref(), Some("from a"));
    b.delete(&k).await.unwrap();
    assert_eq!(a.get::<String>(&k).await, None);
}

#[tokio::test]
async fn redis_entries_carry_an_expiry_and_foreign_data_is_never_returned_or_cleared() {
    let Some(url) = redis_url() else { return };
    let ns = namespace("raw");
    let cache = RedisCache::new(&url, ns.clone()).unwrap().with_max_value_bytes(100);
    let client = redis::Client::open(url.as_str()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    let raw = |k: &CacheKey| format!("caravel-cache:{ns}:{}", k.as_str());

    let k = key(&["k"]);
    cache.set(&k, b"v", MINUTE).await.unwrap();
    let ttl: i64 = redis::cmd("PTTL").arg(raw(&k)).query_async(&mut conn).await.unwrap();
    assert!((1..=60_000).contains(&ttl), "PTTL = {ttl}");

    // Something else wrote these: another format, too large for this instance, another Redis type.
    let (odd, large, list) = (key(&["odd"]), key(&["large"]), key(&["list"]));
    for (k, value) in [(&odd, "{}".to_owned()), (&large, format!("1{}", "x".repeat(101)))] {
        redis::cmd("SET").arg(raw(k)).arg(value).exec_async(&mut conn).await.unwrap();
        assert_eq!(cache.get(k).await.unwrap(), None);
    }
    redis::cmd("RPUSH").arg(raw(&list)).arg("x").exec_async(&mut conn).await.unwrap();
    let wrong = cache.get(&list).await.unwrap_err();
    assert_eq!(wrong.to_string(), "cache backend error: Redis answered WRONGTYPE");
    assert!(cache.get(&k).await.unwrap().is_some(), "one bad key does not suspend the cache");

    // The rate limiter's keys and anything else in this database are out of reach of `clear`.
    let outside = format!("{ns}:login:alice");
    redis::cmd("SET").arg(&outside).arg("1").arg("EX").arg(60).exec_async(&mut conn).await.unwrap();
    cache.clear().await.unwrap();
    let left: Vec<bool> = redis::pipe()
        .cmd("EXISTS")
        .arg(raw(&list))
        .cmd("EXISTS")
        .arg(&outside)
        .query_async(&mut conn)
        .await
        .unwrap();
    assert_eq!(left, [false, true]);
    redis::cmd("DEL").arg(&outside).exec_async(&mut conn).await.unwrap();
}

/// A URL whose password must not show up anywhere.
fn secret_url(port: u16) -> String {
    format!("redis://user:hunter2@127.0.0.1:{port}/0")
}

#[tokio::test]
async fn an_unreachable_redis_is_a_fast_miss() {
    let cache = JsonCache::new(RedisCache::new(&secret_url(1), "down").unwrap()); // never a Redis
    let k = key(&["k"]);
    let start = Instant::now();
    let first = cache.try_get::<u32>(&k).await.unwrap_err();
    assert!(matches!(first, CacheError::Backend(_)), "{first:?}");
    let suspended = Instant::now();
    assert!(matches!(cache.try_get::<u32>(&k).await, Err(CacheError::Suspended)));
    assert_eq!(cache.get::<u32>(&k).await, None);
    assert_eq!(cache.get_or_compute(&k, MINUTE, || async { Ok::<_, ()>(5) }).await, Ok(5));
    assert!(suspended.elapsed() < Duration::from_millis(400), "{:?}", suspended.elapsed());
    // Deletes are attempted even now, so that they are not skipped needlessly.
    assert!(matches!(cache.delete(&k).await, Err(CacheError::Backend(_))));
    // Windows tries a refused port again for about 2 s, so both attempts there end at the limit of 1.5 s.
    let limit = Duration::from_secs(if cfg!(windows) { 4 } else { 2 });
    assert!(start.elapsed() < limit, "{:?}", start.elapsed());
}

#[tokio::test]
async fn a_silent_redis_does_not_hang_callers_or_make_them_queue() {
    // Accepts connections and never answers.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    let cache = JsonCache::new(RedisCache::new(&secret_url(port), "silent").unwrap());
    let start = Instant::now();
    let tasks: Vec<_> = (0..50)
        .map(|_| {
            let cache = cache.clone();
            tokio::spawn(async move { cache.get::<u32>(&key(&["k"])).await })
        })
        .collect();
    for task in tasks {
        assert_eq!(task.await.unwrap(), None);
    }
    assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
    let start = Instant::now();
    assert_eq!(cache.get::<u32>(&key(&["k"])).await, None);
    assert!(start.elapsed() < Duration::from_millis(400), "{:?}", start.elapsed());
}

#[tokio::test]
async fn the_cache_recovers_when_redis_comes_back() {
    let Some(url) = redis_url() else { return };
    let info = redis::Client::open(url.as_str()).unwrap();
    let redis::ConnectionAddr::Tcp(host, port) = info.get_connection_info().addr().clone() else {
        panic!("CARAVEL_TEST_REDIS_URL must be redis://host:port");
    };
    let target = format!("{host}:{port}");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let proxied = url.replacen(&target, &address.to_string(), 1);
    assert_ne!(proxied, url);
    let server = proxy(listener, target.clone());

    // Reads fail fast for a second after a failure; deletes are always attempted, so they show at once
    // whether the connection works.
    let probe = key(&["probe"]);
    let cache = JsonCache::new(RedisCache::new(&proxied, namespace("recovery")).unwrap());
    let k = key(&["k"]);
    cache.set(&k, &1u32, MINUTE).await.unwrap();

    // A dropped connection alone (Redis closes idle ones) goes unnoticed.
    server.abort();
    let _ = server.await;
    let server = proxy(TcpListener::bind(address).await.unwrap(), target.clone());
    assert_eq!(cache.try_get::<u32>(&k).await.unwrap(), Some(1));

    // Redis restarts and is not ready: it accepts connections but refuses commands, including the ones that
    // set up a connection when the URL names a database other than 0.
    server.abort();
    let _ = server.await;
    let server = loading(TcpListener::bind(address).await.unwrap());
    assert!(cache.delete(&probe).await.is_err());
    assert!(cache.delete(&probe).await.is_err());
    server.abort();
    let _ = server.await;
    let server = proxy(TcpListener::bind(address).await.unwrap(), target.clone());
    // The first attempt may still meet the refused connection.
    let _ = cache.delete(&probe).await;
    cache.delete(&probe).await.unwrap();
    assert_eq!(cache.try_get::<u32>(&k).await.unwrap(), Some(1));

    // Gone, then back.
    server.abort();
    let _ = server.await;
    assert!(cache.try_get::<u32>(&k).await.is_err());
    let _server = proxy(TcpListener::bind(address).await.unwrap(), target);
    assert!(matches!(cache.try_get::<u32>(&k).await, Err(CacheError::Suspended)));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(cache.try_get::<u32>(&k).await.unwrap(), Some(1));
    cache.delete(&k).await.unwrap();
}

#[tokio::test]
async fn a_tls_client_never_falls_back_to_plaintext() {
    let Some(url) = redis_url() else { return };
    let tls = url.replacen("redis://", "rediss://", 1);
    let cache = RedisCache::new(&tls, namespace("downgrade")).unwrap();
    assert!(matches!(cache.set(&key(&["k"]), b"v", MINUTE).await, Err(CacheError::Backend(_))));
}

#[tokio::test]
async fn redis_passwords_stay_out_of_debug_output_and_errors() {
    let cache = RedisCache::new(&secret_url(1), "secret").unwrap();
    let mut shown = format!("{cache:?}");
    let error = cache.get(&key(&["k"])).await.unwrap_err();
    shown += &format!("{error} {error:?} {:?}", JsonCache::new(cache));
    for bad in
        ["not a url hunter2", "http://user:hunter2@example.com", "redis://user:hunter2@host/notanumber"]
    {
        let error = RedisCache::new(bad, "secret").unwrap_err();
        assert!(matches!(error, CacheError::InvalidUrl));
        shown += &format!("{error} {error:?}");
    }
    assert!(!shown.contains("hunter2"), "{shown}");

    // A server that refuses the password.
    if let Some(url) = redis_url() {
        let url = url.replacen("redis://", "redis://nobody:hunter2@", 1);
        let error = RedisCache::new(&url, "secret").unwrap().get(&key(&["k"])).await.unwrap_err();
        assert!(!format!("{error} {error:?}").contains("hunter2"), "{error}");
    }
}

#[test]
fn bad_namespaces_are_refused_by_both_backends() {
    for bad in ["", "a:b", "*"] {
        assert!(matches!(MemoryCache::new(bad), Err(CacheError::InvalidNamespace)));
        assert!(matches!(RedisCache::new("redis://127.0.0.1:1", bad), Err(CacheError::InvalidNamespace)));
    }
}
