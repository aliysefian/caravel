# Application cache

`caravel_http::cache` stores computed values for a limited time, in the process's memory (`MemoryCache`) or in a Redis shared
by every instance (`RedisCache`). The framework never uses it on its own: the admin, REST resources and sessions do not read
or write it, so only what your code stores is cached. (The totals of admin and REST lists have their own separate one-second
cache; see [known-issues.md](known-issues.md).)

> **Do not cache permissioned data under a shared key.** A cache does not check permissions: whatever is stored under a key is
> returned to everyone who asks for that key. If the value depends on who is asking — rows limited by a `RowPolicy`, fields
> hidden from some users, "my" anything — build the key with `CacheKey::for_caller`, and check the caller's grants *before*
> reading the cache.

## Example

```rust
use std::time::Duration;

use caravel_core::RowCaller;
use caravel_http::cache::{CacheError, CacheKey, CacheTtl, JsonCache, MemoryCache, RedisCache};

/// Once, at startup. Keep the result in your application state and clone it.
fn open_cache(redis_url: Option<&str>) -> Result<JsonCache, CacheError> {
    Ok(match redis_url {
        Some(url) => JsonCache::new(RedisCache::new(url, "blog-production")?),
        None => JsonCache::new(MemoryCache::new("blog-production")?.with_max_entries(5_000)),
    })
}

/// The same for everybody: a shared key.
async fn published_count(cache: &JsonCache) -> Result<u64, std::io::Error> {
    let key = CacheKey::new(&["published-count"]).expect("a short constant key");
    cache.get_or_compute(&key, CacheTtl::secs::<60>(), || async { count_published().await }).await
}

/// Depends on who asks: the caller is part of the key. (In a REST view, `Caller::row_caller()` gives it.)
async fn my_drafts(cache: &JsonCache, caller: &RowCaller, search: &str) -> Result<Vec<String>, std::io::Error> {
    match CacheKey::for_caller(caller, &["drafts", search]) {
        Ok(key) => cache.get_or_compute(&key, CacheTtl::secs::<30>(), || load_drafts(caller, search)).await,
        // The search text came from a client and is too long for a key: do without the cache.
        Err(_) => load_drafts(caller, search).await,
    }
}

/// After the change has been committed.
async fn after_publishing(cache: &JsonCache) -> Result<(), CacheError> {
    cache.delete(&CacheKey::new(&["published-count"])?).await
}

/// A lifetime that comes from configuration is checked at run time.
fn configured_lifetime(seconds: u64) -> Result<CacheTtl, CacheError> {
    CacheTtl::new(Duration::from_secs(seconds))
}
```

`count_published` and `load_drafts` stand for your own queries.

## Keys, namespaces and lifetimes

* **Keys** are built from parts and are unambiguous whatever the parts contain: `["a:b", "c"]` and `["a", "b:c"]` are different.
  An encoded key is at most 512 bytes; a longer one is an error, not a silent truncation.
* `CacheKey::for_caller` adds the superuser flag, user id and username, and never equals a `CacheKey::new` key. **Grants are not
  part of it**: a permission revoked now does not remove what that user cached a minute ago, which is why the check comes first.
* A **namespace** (1–64 ASCII letters, digits, `.`, `_`, `-`) is required. Give every application and environment that shares a
  Redis its own; Redis keys are `caravel-cache:<namespace>:<key>`.
* Every entry needs a **lifetime** from 1 ms to 30 days. There is no default and no "forever".
* Values are JSON and are recognised by shape only. A value that no longer deserializes is a miss, but a *compatible* shape is
  accepted: use different keys for different types, and add a version part (`"v2"`) when a field changes meaning.

## Limits

| | `MemoryCache` | `RedisCache` |
|---|---|---|
| Largest value | 1 MiB (`with_max_value_bytes`) | 1 MiB (`with_max_value_bytes`) |
| Total size | 10 000 entries **and** 64 MiB (`with_max_entries`, `with_max_bytes`) | your Redis `maxmemory` and eviction policy |
| When full | expired entries go first, then the least recently used | as configured in Redis |
| Shared between instances | no: a delete in one process does not reach the others | yes |

## When something fails

| Call | Backend unreachable |
|---|---|
| `JsonCache::get` | `None`, with a warning in the log |
| `JsonCache::try_get` | the error |
| `JsonCache::get_or_compute` | computes and returns the value, with a warning |
| `set`, `delete`, `clear` | the error |

* **A failed `delete` can leave the old value in place, and it is served again once the cache is back, until its lifetime ends.**
  The same is true of a failed `set` over an existing entry. The lifetime is the only bound that always holds, so choose one you
  can live with. A write that fails with `CacheError::Backend` may still have happened.
* An attempt to reach an unreachable Redis takes about 1.5 seconds at most. For a second afterwards reads and writes fail
  immediately (`CacheError::Suspended`); then one request tries again. `delete` and `clear` are always attempted.
* `clear` removes the instance's own namespace only, using `SCAN` (never `KEYS` or `FLUSHDB`). It walks the whole Redis database,
  so it is slow on a large one, and it is not atomic: entries written meanwhile may survive.

## `get_or_compute`

Within one process, callers asking for the same missing key wait for one computation and share its result. Clone one `JsonCache`
instead of wrapping the backend twice, because clones share that bookkeeping.

* Errors are returned to the caller whose computation failed and are never cached; the callers waiting then try one at a time.
* If the computing request is cancelled or panics, the next one waiting takes over.
* A `set`, `delete` or `clear` during a computation keeps its (now outdated) result out of the cache. This works within a process
  only. With several instances, another one may read the old state just before your write and store it just after your
  `delete`; the lifetime bounds that too. Several processes may also compute the same key at the same time.
* Do not call `get_or_compute` for a key from inside the computation of the same key: it would wait for itself.

## Redis

`rediss://` URLs use TLS with the same verification as the login limiter ([production.md](production.md)). The URL, which
usually contains a password, does not appear in errors, logs or `Debug` output. Cached values are stored unencrypted, so treat
that Redis as you would the database they came from. Redis Cluster is not supported.
