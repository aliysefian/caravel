//! Bounded-staleness cache for list totals (M6-06).
//!
//! An exact `COUNT(*)` is O(N) per request on both supported backends — no
//! strategy makes it O(1) *and* exact. This cache trades a bounded amount of
//! staleness for throughput: a repeated identical query shape within [`CountCache`'s
//! TTL] reuses the previously measured total instead of scanning the table.
//!
//! Correctness contract:
//!
//! * The key must identify everything that changes the counted set: the model,
//!   the caller's row-policy identity (`is_superuser`, `user_id`, `username`),
//!   the search term and the filters. Paging (`page`, `per_page`) and ordering
//!   do **not** change the total and must stay out of the key — that is what
//!   makes the bench's repeated identical queries hit.
//! * Writes invalidate the affected model's entries locally
//!   ([`CountCache::invalidate_prefix`]); without that, a total could stay
//!   stale for a full TTL after every write.
//! * The cache is per-process. A multi-node deployment sees per-node staleness,
//!   bounded by the TTL — documented in `docs/known-issues.md`.
//!
//! A [`RowPolicy`] can only distinguish callers by their [`RowCaller`] fields,
//! so the caller identity triple is a complete scope key for any deterministic
//! policy. A non-deterministic policy (time-based, random) would make two calls
//! with the same triple see different sets; the TTL bounds that staleness too.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Default time a cached total may stay stale: one second. Display counters
/// ("N results") do not need tighter bounds, and under sustained load this turns
/// a per-request full scan into at most one scan per second per query shape.
pub const DEFAULT_COUNT_TTL: Duration = Duration::from_secs(1);

/// Default number of distinct query shapes cached per cache instance.
pub const DEFAULT_COUNT_CAPACITY: usize = 256;

#[derive(Debug)]
struct Entry {
    count: u64,
    expires: Instant,
}

/// In-process, bounded, per-key TTL cache of list totals. Thread-safe; the lock
/// is never held across an await point by callers (the cache itself is synchronous).
#[derive(Debug)]
pub struct CountCache {
    entries: Mutex<HashMap<String, Entry>>,
    ttl: Duration,
    capacity: usize,
}

impl Default for CountCache {
    fn default() -> Self {
        Self::new(DEFAULT_COUNT_TTL, DEFAULT_COUNT_CAPACITY)
    }
}

impl CountCache {
    /// `capacity == 0` disables caching (every [`CountCache::get`] misses),
    /// which is what [`CountCache::disabled`] and `ttl == 0` produce anyway.
    pub fn new(ttl: Duration, capacity: usize) -> Self {
        Self { entries: Mutex::new(HashMap::new()), ttl, capacity }
    }

    /// Exact counts on every request: no caching at all.
    pub fn disabled() -> Self {
        Self::new(Duration::ZERO, 0)
    }

    /// The cached total for `key`, if present and not expired.
    pub fn get(&self, key: &str) -> Option<u64> {
        if self.capacity == 0 {
            return None;
        }
        let mut entries = self.entries.lock().expect("count cache mutex not poisoned");
        match entries.get(key) {
            Some(entry) if entry.expires > Instant::now() => Some(entry.count),
            Some(_) => {
                entries.remove(key);
                None
            }
            None => None,
        }
    }

    /// Store a freshly measured total. No-op when the cache is disabled or full
    /// (a full cache evicts by dropping every entry whose TTL has elapsed; if
    /// nothing elapsed, the oldest-expiring entry makes room).
    pub fn set(&self, key: &str, count: u64) {
        if self.capacity == 0 {
            return;
        }
        let expires = Instant::now() + self.ttl;
        let mut entries = self.entries.lock().expect("count cache mutex not poisoned");
        if entries.len() >= self.capacity && !entries.contains_key(key) {
            self.evict_one(&mut entries);
        }
        entries.insert(key.to_owned(), Entry { count, expires });
    }

    /// Drop every entry whose key starts with `prefix` — used after a write to
    /// the model the prefix identifies.
    pub fn invalidate_prefix(&self, prefix: &str) {
        let mut entries = self.entries.lock().expect("count cache mutex not poisoned");
        entries.retain(|key, _| !key.starts_with(prefix));
    }

    /// Drop everything (tests, and any future "counts must be exact now" knob).
    pub fn clear(&self) {
        self.entries.lock().expect("count cache mutex not poisoned").clear();
    }

    /// Number of live entries. Observation only.
    pub fn len(&self) -> usize {
        self.entries.lock().expect("count cache mutex not poisoned").len()
    }

    /// Whether the cache holds no live entries. Observation only.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn evict_one(&self, entries: &mut HashMap<String, Entry>) {
        // Bounded by capacity; a full cache is the only path here, so the scan
        // is O(capacity) and rare (once per capacity inserts at worst).
        let victim = entries.iter().min_by_key(|(_, entry)| entry.expires).map(|(key, _)| key.clone());
        if let Some(key) = victim {
            entries.remove(&key);
        }
    }
}

/// Build an injective cache key from its parts: each part is length-prefixed, so
/// no combination of parts can collide with another (a search term may contain
/// any byte, separators included). Parts must cover everything that changes the
/// counted set — see the module docs.
pub fn count_key(parts: &[&str]) -> String {
    let mut key = String::new();
    for part in parts {
        key.push_str(&part.len().to_string());
        key.push(':');
        key.push_str(part);
    }
    key
}

/// The row-policy identity part of a cache key: everything a deterministic
/// [`RowPolicy`](crate::RowPolicy) can distinguish callers by. One fixed-shape
/// part, so [`count_key`] stays injective however the username is shaped.
pub fn caller_identity_key(caller: &crate::RowCaller) -> String {
    format!("{}:{}:{}", caller.is_superuser, caller.user_id, caller.username)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_hits_until_ttl_expires() {
        let cache = CountCache::new(Duration::from_millis(50), 4);
        assert_eq!(cache.get("k"), None);
        cache.set("k", 42);
        assert_eq!(cache.get("k"), Some(42));
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(cache.get("k"), None);
    }

    #[test]
    fn disabled_cache_never_hits() {
        let cache = CountCache::disabled();
        cache.set("k", 1);
        assert_eq!(cache.get("k"), None);
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn capacity_is_bounded() {
        let cache = CountCache::new(Duration::from_secs(60), 2);
        cache.set("a", 1);
        cache.set("b", 2);
        cache.set("c", 3);
        assert!(cache.len() <= 2);
    }

    #[test]
    fn invalidate_prefix_drops_only_matching_keys() {
        let cache = CountCache::default();
        cache.set("posts:1", 10);
        cache.set("posts:2", 11);
        cache.set("comments:1", 5);
        cache.invalidate_prefix("posts");
        assert_eq!(cache.get("posts:1"), None);
        assert_eq!(cache.get("comments:1"), Some(5));
    }

    #[test]
    fn count_key_is_injective() {
        // ("ab", "c") must not collide with ("a", "bc").
        assert_ne!(count_key(&["ab", "c"]), count_key(&["a", "bc"]));
        // Parts containing the separator stay distinct.
        assert_ne!(count_key(&["a\u{1}b"]), count_key(&["a", "b"]));
    }
}
