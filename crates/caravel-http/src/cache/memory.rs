use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use async_trait::async_trait;

use super::{Cache, CacheError, CacheKey, CacheTtl, DEFAULT_MAX_VALUE_BYTES, check_namespace};

/// What an entry costs besides its key and value (map nodes, allocations). An estimate, on the high side,
/// so that many tiny entries still count against the byte limit.
const ENTRY_OVERHEAD: usize = 256;

/// In-process cache, bounded by entry count **and** total bytes. When full it drops expired entries, then
/// the least recently used ones.
///
/// Each instance owns its entries: two instances never see each other's, even with the same namespace, and
/// another process has its own copy (deleting here does not delete there). Use [`RedisCache`] to share.
///
/// [`RedisCache`]: super::RedisCache
pub struct MemoryCache {
    namespace: String,
    max_entries: usize,
    max_bytes: usize,
    max_value_bytes: usize,
    store: Mutex<Store>,
}

struct Entry {
    value: Arc<[u8]>,
    expires: Instant,
    /// Position in `Store::by_expiry`, together with `expires`.
    id: u64,
    /// Position in `Store::by_use`.
    used: u64,
}

/// The entries plus two orderings of them; the three always describe the same set of keys.
#[derive(Default)]
struct Store {
    entries: HashMap<Arc<str>, Entry>,
    by_use: BTreeMap<u64, Arc<str>>,
    by_expiry: BTreeMap<(Instant, u64), Arc<str>>,
    bytes: usize,
    tick: u64,
}

fn cost(key: &str, value: &[u8]) -> usize {
    key.len() + value.len() + ENTRY_OVERHEAD
}

impl Store {
    fn next_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    fn remove(&mut self, key: &str) {
        if let Some(entry) = self.entries.remove(key) {
            self.by_use.remove(&entry.used);
            self.by_expiry.remove(&(entry.expires, entry.id));
            self.bytes -= cost(key, &entry.value);
        }
    }

    fn remove_expired(&mut self, now: Instant) {
        while let Some((&(expires, _), key)) = self.by_expiry.first_key_value()
            && expires <= now
        {
            let key = key.clone();
            self.remove(&key);
        }
    }

    fn get(&mut self, key: &str, now: Instant) -> Option<Arc<[u8]>> {
        if self.entries.get(key)?.expires <= now {
            self.remove(key);
            return None;
        }
        let tick = self.next_tick();
        let entry = self.entries.get_mut(key)?;
        if let Some(shared_key) = self.by_use.remove(&entry.used) {
            self.by_use.insert(tick, shared_key);
        }
        entry.used = tick;
        Some(entry.value.clone())
    }

    fn insert(&mut self, key: &str, value: Arc<[u8]>, expires: Instant) {
        let tick = self.next_tick();
        let key: Arc<str> = key.into();
        self.bytes += cost(&key, &value);
        self.by_use.insert(tick, key.clone());
        self.by_expiry.insert((expires, tick), key.clone());
        self.entries.insert(key, Entry { value, expires, id: tick, used: tick });
    }
}

impl MemoryCache {
    pub const DEFAULT_MAX_ENTRIES: usize = 10_000;
    /// 64 MiB.
    pub const DEFAULT_MAX_BYTES: usize = 64 * 1024 * 1024;

    /// A cache with the default limits: 10 000 entries, 64 MiB in total, 1 MiB per value.
    pub fn new(namespace: impl Into<String>) -> Result<Self, CacheError> {
        Ok(Self {
            namespace: check_namespace(namespace.into())?,
            max_entries: Self::DEFAULT_MAX_ENTRIES,
            max_bytes: Self::DEFAULT_MAX_BYTES,
            max_value_bytes: DEFAULT_MAX_VALUE_BYTES,
            store: Mutex::default(),
        })
    }

    /// Hold at most `max` entries (at least one).
    pub fn with_max_entries(mut self, max: usize) -> Self {
        self.max_entries = max.max(1);
        self
    }

    /// Hold at most `max` bytes of keys, values and estimated bookkeeping (256 bytes an entry). An entry
    /// that could never fit is refused with [`CacheError::ValueTooLarge`].
    pub fn with_max_bytes(mut self, max: usize) -> Self {
        self.max_bytes = max;
        self
    }

    /// Refuse values longer than `max` bytes.
    pub fn with_max_value_bytes(mut self, max: usize) -> Self {
        self.max_value_bytes = max;
        self
    }

    /// Entries currently held, including expired ones that have not been dropped yet.
    pub fn len(&self) -> usize {
        self.store().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes currently counted against the limit of [`MemoryCache::with_max_bytes`].
    pub fn used_bytes(&self) -> usize {
        self.store().bytes
    }

    /// Never held across an await point.
    fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().expect("memory cache mutex not poisoned")
    }
}

impl std::fmt::Debug for MemoryCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryCache").field("namespace", &self.namespace).finish_non_exhaustive()
    }
}

#[async_trait]
impl Cache for MemoryCache {
    fn namespace(&self) -> &str {
        &self.namespace
    }

    async fn get(&self, key: &CacheKey) -> Result<Option<Vec<u8>>, CacheError> {
        // Copied after the lock is released.
        let value = self.store().get(key.as_str(), Instant::now());
        Ok(value.map(|value| value.to_vec()))
    }

    async fn set(&self, key: &CacheKey, value: &[u8], ttl: CacheTtl) -> Result<(), CacheError> {
        let key = key.as_str();
        let max = self.max_value_bytes.min(self.max_bytes.saturating_sub(cost(key, &[])));
        if value.len() > max || cost(key, &[]) > self.max_bytes {
            return Err(CacheError::ValueTooLarge { size: value.len(), max });
        }
        let value: Arc<[u8]> = value.into();
        let needed = cost(key, &value);
        let now = Instant::now();
        let mut store = self.store();
        store.remove(key);
        store.remove_expired(now);
        while store.entries.len() >= self.max_entries || store.bytes + needed > self.max_bytes {
            let Some(oldest) = store.by_use.first_key_value().map(|(_, key)| key.clone()) else { break };
            store.remove(&oldest);
        }
        store.insert(key, value, now + ttl.get());
        Ok(())
    }

    async fn delete(&self, key: &CacheKey) -> Result<(), CacheError> {
        self.store().remove(key.as_str());
        Ok(())
    }

    async fn clear(&self) -> Result<(), CacheError> {
        let old = std::mem::take(&mut *self.store());
        drop(old); // freed after the lock is released
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn key(name: &str) -> CacheKey {
        CacheKey::new(&[name]).unwrap()
    }

    fn assert_consistent(cache: &MemoryCache) {
        let store = cache.store();
        assert_eq!(store.entries.len(), store.by_use.len());
        assert_eq!(store.entries.len(), store.by_expiry.len());
        assert_eq!(store.bytes, store.entries.iter().map(|(k, e)| cost(k, &e.value)).sum::<usize>());
        for (key, entry) in &store.entries {
            assert_eq!(store.by_use.get(&entry.used), Some(key));
            assert_eq!(store.by_expiry.get(&(entry.expires, entry.id)), Some(key));
        }
    }

    #[tokio::test]
    async fn hostile_distinct_keys_stay_within_both_bounds() {
        let ttl = CacheTtl::secs::<60>();
        let cache = MemoryCache::new("t").unwrap().with_max_entries(100).with_max_bytes(20_000);
        for i in 0..5_000 {
            // Sizes vary so that sometimes the count and sometimes the bytes are the limit.
            cache.set(&key(&format!("{i}:\0*{i}")), &vec![b'x'; i % 700], ttl).await.unwrap();
            assert!(cache.len() <= 100 && cache.used_bytes() <= 20_000, "after {i}");
        }
        assert!(!cache.is_empty());
        assert_consistent(&cache);

        // Many empty values: only the entry limit and the per-entry overhead hold them back.
        let cache = MemoryCache::new("t").unwrap().with_max_entries(usize::MAX).with_max_bytes(10_000);
        for i in 0..5_000 {
            cache.set(&key(&i.to_string()), b"", ttl).await.unwrap();
        }
        assert!(cache.len() < 10_000 / ENTRY_OVERHEAD + 1 && cache.used_bytes() <= 10_000);
        assert_consistent(&cache);
    }

    #[tokio::test]
    async fn the_least_recently_used_entry_goes_first_but_expired_ones_before_it() {
        let ttl = CacheTtl::secs::<60>();
        let cache = MemoryCache::new("t").unwrap().with_max_entries(3);
        for name in ["a", "b", "c"] {
            cache.set(&key(name), b"v", ttl).await.unwrap();
        }
        cache.get(&key("a")).await.unwrap().unwrap();
        cache.set(&key("d"), b"v", ttl).await.unwrap();
        assert!(cache.get(&key("b")).await.unwrap().is_none(), "b was the least recently used");
        assert!(cache.get(&key("a")).await.unwrap().is_some());

        let short = CacheTtl::new(Duration::from_millis(5)).unwrap();
        cache.set(&key("d"), b"v", short).await.unwrap();
        tokio::time::sleep(Duration::from_millis(15)).await;
        cache.set(&key("e"), b"v", ttl).await.unwrap();
        for name in ["a", "c", "e"] {
            assert!(cache.get(&key(name)).await.unwrap().is_some(), "{name} must outlive the expired d");
        }
        assert_consistent(&cache);
    }

    #[tokio::test]
    async fn replacing_and_deleting_keep_the_accounting_right() {
        let ttl = CacheTtl::secs::<60>();
        let cache = MemoryCache::new("t").unwrap();
        for size in [10, 1_000, 0, 500] {
            cache.set(&key("a"), &vec![0; size], ttl).await.unwrap();
            assert_eq!((cache.len(), cache.used_bytes()), (1, cost(key("a").as_str(), &[]) + size));
        }
        cache.delete(&key("absent")).await.unwrap();
        cache.delete(&key("a")).await.unwrap();
        assert_eq!((cache.len(), cache.used_bytes()), (0, 0));
        cache.set(&key("a"), b"v", ttl).await.unwrap();
        cache.clear().await.unwrap();
        assert_eq!((cache.len(), cache.used_bytes()), (0, 0));
        assert_consistent(&cache);
    }

    #[tokio::test]
    async fn an_entry_that_can_never_fit_is_refused_without_evicting_the_others() {
        let ttl = CacheTtl::secs::<60>();
        let cache = MemoryCache::new("t").unwrap().with_max_bytes(1_000);
        cache.set(&key("a"), b"v", ttl).await.unwrap();
        let refused = cache.set(&key("b"), &[0; 1_000], ttl).await;
        assert!(matches!(refused, Err(CacheError::ValueTooLarge { size: 1_000, .. })), "{refused:?}");
        assert!(cache.get(&key("a")).await.unwrap().is_some());

        let none = MemoryCache::new("t").unwrap().with_max_bytes(0);
        assert!(none.set(&key("a"), b"", ttl).await.is_err());
        let one = MemoryCache::new("t").unwrap().with_max_entries(0);
        one.set(&key("a"), b"", ttl).await.unwrap();
        assert_eq!(one.len(), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_use_keeps_the_bounds_and_the_bookkeeping() {
        let cache = Arc::new(MemoryCache::new("t").unwrap().with_max_entries(50).with_max_bytes(30_000));
        let tasks: Vec<_> = (0..8usize)
            .map(|t| {
                let cache = cache.clone();
                tokio::spawn(async move {
                    for i in 0..2_000usize {
                        let k = key(&((i * 7 + t) % 120).to_string());
                        let ttl = CacheTtl::new(Duration::from_millis(1 + (i % 5) as u64)).unwrap();
                        match i % 10 {
                            0 => cache.delete(&k).await.unwrap(),
                            1..=5 => cache.set(&k, k.as_str().as_bytes(), ttl).await.unwrap(),
                            _ => {
                                if let Some(v) = cache.get(&k).await.unwrap() {
                                    assert_eq!(v, k.as_str().as_bytes());
                                }
                            }
                        }
                        assert!(cache.len() <= 50);
                    }
                })
            })
            .collect();
        for task in tasks {
            task.await.unwrap();
        }
        assert_consistent(&cache);
    }
}
