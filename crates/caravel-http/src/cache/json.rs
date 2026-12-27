use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{Cache, CacheError, CacheKey, CacheTtl};

/// Typed values (as JSON) on top of a [`Cache`] backend.
///
/// Cloning is cheap, and clones share the bookkeeping behind [`JsonCache::get_or_compute`]: create one per
/// application and clone it, rather than wrapping the same backend again.
///
/// Values are recognised by JSON shape only. Reading a type that does not match what is stored is a miss,
/// but a *compatible* shape (an integer read as a float, a struct whose fields are all optional) is
/// accepted, so use different keys for different types.
#[derive(Clone)]
pub struct JsonCache {
    backend: Arc<dyn Cache>,
    flights: Arc<Mutex<HashMap<CacheKey, Arc<Flight>>>>,
}

/// One computation in progress. Whoever holds the lock computes; the JSON it leaves is for those waiting.
type Flight = tokio::sync::Mutex<Option<Vec<u8>>>;

impl std::fmt::Debug for JsonCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JsonCache").field("namespace", &self.backend.namespace()).finish_non_exhaustive()
    }
}

impl JsonCache {
    /// Accepts a backend by value or an existing `Arc<dyn Cache>`.
    pub fn new(backend: impl Cache + 'static) -> Self {
        Self { backend: Arc::new(backend), flights: Arc::default() }
    }

    /// The untyped backend. Changes made through it are invisible to computations in progress; see
    /// [`JsonCache::get_or_compute`].
    pub fn backend(&self) -> &dyn Cache {
        &*self.backend
    }

    /// The value under `key`, or `None` if there is none, if it does not deserialize into `T`, or if the
    /// backend failed (logged as a warning). Use [`JsonCache::try_get`] to learn about failures.
    pub async fn get<T: DeserializeOwned>(&self, key: &CacheKey) -> Option<T> {
        self.try_get(key).await.unwrap_or_else(|e| {
            self.log("read", &e);
            None
        })
    }

    /// Like [`JsonCache::get`], but a backend failure is an error. A value that does not deserialize is
    /// still `Ok(None)`.
    pub async fn try_get<T: DeserializeOwned>(&self, key: &CacheKey) -> Result<Option<T>, CacheError> {
        Ok(self.backend.get(key).await?.and_then(|json| self.parse(&json)))
    }

    /// Store `value` for `ttl`. On an error the previous value, if any, may still be served until its own
    /// lifetime ends. An outage reports an error here: do not fail a request over it unless that matters.
    pub async fn set<T: Serialize + ?Sized>(
        &self,
        key: &CacheKey,
        value: &T,
        ttl: CacheTtl,
    ) -> Result<(), CacheError> {
        let json = serde_json::to_vec(value).map_err(CacheError::Serialize)?;
        self.flights().remove(key);
        self.backend.set(key, &json, ttl).await
    }

    /// Remove `key`, after the change that made it stale has been committed. A computation in progress in
    /// this process does not put the old value back.
    ///
    /// **On an error the entry may survive and be served until its lifetime ends.** The lifetime is the only
    /// guarantee during an outage; retry, or treat it as the staleness you accept.
    pub async fn delete(&self, key: &CacheKey) -> Result<(), CacheError> {
        self.flights().remove(key);
        self.backend.delete(key).await
    }

    /// Remove everything in this cache's namespace, with the caveats of [`Cache::clear`].
    pub async fn clear(&self) -> Result<(), CacheError> {
        self.flights().clear();
        self.backend.clear().await
    }

    /// The cached value, or the result of `compute`, stored for `ttl`.
    ///
    /// * Within this process (this cache and its clones) one computation per key runs at a time; the other
    ///   callers wait and share its result. Other processes may compute the same key concurrently.
    /// * An error is returned to the caller whose computation failed and is not cached. Those waiting then
    ///   try in turn, one at a time.
    /// * If the computing caller is cancelled or panics, the next one waiting takes over.
    /// * The cache cannot make this fail: if it is unreachable, or refuses the value (too large, not
    ///   serializable), the computed value is still returned and a warning is logged.
    /// * [`set`](JsonCache::set), [`delete`](JsonCache::delete) and [`clear`](JsonCache::clear) called during
    ///   a computation keep its result out of the cache, and later callers do not wait for it but start
    ///   afresh. Another *process* cannot be told: a value it read before your write can land after your
    ///   `delete`, and lives until `ttl` ends.
    ///
    /// `compute` must not call `get_or_compute` with the same key: it would wait for itself.
    pub async fn get_or_compute<T, E, F, Fut>(
        &self,
        key: &CacheKey,
        ttl: CacheTtl,
        compute: F,
    ) -> Result<T, E>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        if let Some(value) = self.get(key).await {
            return Ok(value);
        }
        let seat = self.join(key);
        let mut result = seat.flight.lock().await;
        if let Some(value) = result.as_ref().and_then(|json| self.parse(json)) {
            // Normally done already, unless the computing caller was cancelled while storing.
            self.detach(key, &seat.flight);
            return Ok(value);
        }
        // Another computation may have finished between the miss above and joining.
        if let Some(value) = self.get(key).await {
            return Ok(value);
        }
        let value = compute().await?;
        match serde_json::to_vec(&value) {
            Ok(json) => {
                self.store(key, &json, ttl, &seat.flight).await;
                *result = Some(json);
            }
            Err(e) => self.log("write", &CacheError::Serialize(e)),
        }
        // From here on callers find the value in the cache; the flight only serves those already waiting, so
        // that nothing is handed out beyond its lifetime.
        self.detach(key, &seat.flight);
        Ok(value)
    }

    /// Store a computed value unless `key` was written or deleted since the computation began.
    async fn store(&self, key: &CacheKey, json: &[u8], ttl: CacheTtl, flight: &Arc<Flight>) {
        if !self.is_current(key, flight) {
            return;
        }
        if let Err(e) = self.backend.set(key, json, ttl).await {
            self.log("write", &e);
        }
        // A delete that ran while the value was on its way may have come too early to remove it.
        if !self.is_current(key, flight)
            && let Err(e) = self.backend.delete(key).await
        {
            self.log("delete", &e);
        }
    }

    fn join(&self, key: &CacheKey) -> Seat<'_> {
        let flight = self.flights().entry(key.clone()).or_default().clone();
        Seat { cache: self, key: key.clone(), flight }
    }

    fn is_current(&self, key: &CacheKey, flight: &Arc<Flight>) -> bool {
        self.flights().get(key).is_some_and(|current| Arc::ptr_eq(current, flight))
    }

    fn detach(&self, key: &CacheKey, flight: &Arc<Flight>) {
        let mut flights = self.flights();
        if flights.get(key).is_some_and(|current| Arc::ptr_eq(current, flight)) {
            flights.remove(key);
        }
    }

    /// Never held across an await point.
    fn flights(&self) -> MutexGuard<'_, HashMap<CacheKey, Arc<Flight>>> {
        self.flights.lock().expect("cache flights mutex not poisoned")
    }

    fn parse<T: DeserializeOwned>(&self, json: &[u8]) -> Option<T> {
        // The serde error can quote the value, so it is not logged.
        serde_json::from_slice(json)
            .inspect_err(|_| {
                tracing::debug!(
                    namespace = self.backend.namespace(),
                    "a cached value does not have the expected type"
                )
            })
            .ok()
    }

    fn log(&self, operation: &str, error: &CacheError) {
        let namespace = self.backend.namespace();
        match error {
            // The failure that caused this was logged; during an outage every request ends up here.
            CacheError::Suspended => tracing::debug!(namespace, operation, "cache skipped"),
            _ => {
                tracing::warn!(namespace, operation, %error, "cache operation failed; continuing without it")
            }
        }
    }
}

/// A caller's place in a flight. The last one to leave removes the flight, however it leaves (returned,
/// failed, cancelled or panicked), so abandoned keys do not accumulate.
struct Seat<'a> {
    cache: &'a JsonCache,
    key: CacheKey,
    flight: Arc<Flight>,
}

impl Drop for Seat<'_> {
    fn drop(&mut self) {
        // References are only added (`join`) and dropped (here) under this lock, so the count is exact.
        let mut flights = self.cache.flights();
        let flight = std::mem::take(&mut self.flight);
        if let Some(current) = flights.get(&self.key)
            && Arc::ptr_eq(current, &flight)
        {
            drop(flight);
            if Arc::strong_count(current) == 1 {
                flights.remove(&self.key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::cache::MemoryCache;

    /// However callers leave, no bookkeeping stays behind for their keys.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn finished_failed_cancelled_and_panicked_flights_are_forgotten() {
        let cache = JsonCache::new(MemoryCache::new("t").unwrap());
        let ttl = CacheTtl::secs::<60>();
        let tasks: Vec<_> = (0..400u32)
            .map(|i| {
                let cache = cache.clone();
                tokio::spawn(async move {
                    let key = CacheKey::new(&[&(i % 20).to_string()]).unwrap();
                    let call = cache.get_or_compute(&key, ttl, || async {
                        tokio::time::sleep(Duration::from_micros(u64::from(i))).await;
                        match i % 4 {
                            0 => panic!("expected by this test"),
                            1 => Err("failed"),
                            _ => Ok(i),
                        }
                    });
                    let _ = tokio::time::timeout(Duration::from_millis(u64::from(i % 7)), call).await;
                })
            })
            .collect();
        for task in tasks {
            let _ = task.await;
        }
        assert!(cache.flights().is_empty(), "{} left", cache.flights().len());
    }
}
