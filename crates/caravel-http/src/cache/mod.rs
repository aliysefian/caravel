//! An application cache with explicit keys and explicit lifetimes, in memory ([`MemoryCache`]) or shared
//! through Redis ([`RedisCache`]).
//!
//! # Permissioned data
//!
//! **A cache does not check permissions.** Whatever is stored under a key is returned to everybody who asks
//! for that key. Never cache something that depends on who is asking (rows filtered by a
//! [`RowPolicy`](caravel_core::RowPolicy), fields hidden from some users, "my" anything) under a key that
//! does not contain the caller: build such keys with [`CacheKey::for_caller`]. Check the caller's grants
//! *before* reading the cache, too: a grant revoked now does not remove what was cached a minute ago.
//!
//! Nothing in the framework uses this cache on its own: the admin, REST resources and sessions never read
//! or write it. Only what an application stores is in it.
//!
//! # Layers
//!
//! * [`Cache`] — the object-safe backend trait: bytes in, bytes out, every failure reported.
//! * [`JsonCache`] — what applications normally use: typed values, outages turned into misses, and
//!   [`JsonCache::get_or_compute`], which runs one computation per key at a time within the process.
//!
//! ```
//! use caravel_http::cache::{CacheError, CacheKey, CacheTtl, JsonCache, MemoryCache};
//!
//! # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
//! // One per application, kept in its state and cloned.
//! let cache = JsonCache::new(MemoryCache::new("blog")?);
//!
//! let key = CacheKey::new(&["post-count", "published"])?;
//! let count: u64 = cache
//!     .get_or_compute(&key, CacheTtl::secs::<60>(), || async {
//!         Ok::<_, std::io::Error>(42) // the expensive query
//!     })
//!     .await
//!     .unwrap();
//! assert_eq!(count, 42);
//!
//! // After a write that changes the answer:
//! cache.delete(&key).await?;
//! # Ok::<_, CacheError>(())
//! # }).unwrap();
//! ```

mod json;
mod memory;
mod redis;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use caravel_core::{RowCaller, caller_identity_key, count_key};

pub use self::json::JsonCache;
pub use self::memory::MemoryCache;
pub use self::redis::RedisCache;

/// Longest encoded [`CacheKey`], in bytes. The encoding adds a few bytes per part.
pub const MAX_KEY_BYTES: usize = 512;

/// Longest cache namespace, in bytes.
pub const MAX_NAMESPACE_BYTES: usize = 64;

/// Largest value a backend accepts unless configured otherwise: 1 MiB.
pub const DEFAULT_MAX_VALUE_BYTES: usize = 1024 * 1024;

/// What can go wrong. Messages never contain keys, values or connection URLs.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CacheError {
    #[error("a cache namespace is 1 to {MAX_NAMESPACE_BYTES} ASCII letters, digits, `.`, `_` or `-`")]
    InvalidNamespace,
    #[error("a cache key needs at least one part")]
    EmptyKey,
    #[error("the encoded cache key is {size} bytes, more than {MAX_KEY_BYTES}")]
    KeyTooLong { size: usize },
    #[error("a cache lifetime must be between 1 ms and {} days", CacheTtl::MAX.as_secs() / 86_400)]
    InvalidTtl,
    #[error("the value is {size} bytes, more than the {max} this cache accepts")]
    ValueTooLarge { size: usize, max: usize },
    #[error("invalid Redis URL (expected `redis://` or `rediss://`)")]
    InvalidUrl,
    #[error("the value cannot be serialized to JSON: {0}")]
    Serialize(#[source] serde_json::Error),
    /// The backend was tried and failed. A write that ends this way may or may not have happened.
    #[error("cache backend error: {0}")]
    Backend(String),
    /// The backend failed moments ago, so it was not tried again.
    #[error("the cache backend failed a moment ago and is not being retried yet")]
    Suspended,
}

/// How long an entry may be used. There is no default and no "forever": at least 1 ms, at most
/// [`CacheTtl::MAX`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CacheTtl(Duration);

impl CacheTtl {
    /// 30 days.
    pub const MAX: Duration = Duration::from_secs(30 * 86_400);

    /// A lifetime computed or configured at run time.
    pub const fn new(ttl: Duration) -> Result<Self, CacheError> {
        // Redis lifetimes are whole milliseconds, so anything shorter would be zero.
        if ttl.as_millis() == 0 || ttl.as_nanos() > Self::MAX.as_nanos() {
            return Err(CacheError::InvalidTtl);
        }
        Ok(Self(ttl))
    }

    /// A lifetime written in the source, checked by the compiler: `CacheTtl::secs::<60>()`. Zero, or more
    /// than [`CacheTtl::MAX`], does not compile:
    ///
    /// ```compile_fail
    /// caravel_http::cache::CacheTtl::secs::<0>();
    /// ```
    pub const fn secs<const SECS: u64>() -> Self {
        const { assert!(SECS > 0 && SECS <= Self::MAX.as_secs(), "cache lifetime out of range") };
        Self(Duration::from_secs(SECS))
    }

    pub const fn get(self) -> Duration {
        self.0
    }
}

/// A cache key, built from parts and unambiguous whatever they contain: `["a:b", "c"]` and `["a", "b:c"]`
/// are different keys. Untrusted text is therefore safe as a part, but an over-long key is refused
/// ([`CacheError::KeyTooLong`]), so bound such text first or skip the cache for it.
///
/// Start with a constant that names what is stored, and include everything that changes the value. Values
/// are read back by JSON shape only, so add a version part (`"v2"`) when a type's meaning changes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheKey(String);

impl CacheKey {
    /// A key whose value is the same for **everyone**. For anything that depends on who is asking, use
    /// [`CacheKey::for_caller`].
    pub fn new(parts: &[&str]) -> Result<Self, CacheError> {
        Self::build('s', None, parts)
    }

    /// A key private to one caller: it contains everything a deterministic row policy can tell callers
    /// apart by (superuser flag, id and username), and never equals a [`CacheKey::new`] key.
    ///
    /// Grants are not part of it. Check them before reading the cache.
    pub fn for_caller(caller: &RowCaller, parts: &[&str]) -> Result<Self, CacheError> {
        Self::build('u', Some(&caller_identity_key(caller)), parts)
    }

    fn build(kind: char, identity: Option<&str>, parts: &[&str]) -> Result<Self, CacheError> {
        if parts.is_empty() {
            return Err(CacheError::EmptyKey);
        }
        // Check the raw size first, so an oversized part is refused without being copied.
        let raw = identity.iter().chain(parts).fold(0usize, |sum, part| sum.saturating_add(part.len()));
        if raw > MAX_KEY_BYTES {
            return Err(CacheError::KeyTooLong { size: raw });
        }
        let mut key = String::from(kind);
        if let Some(identity) = identity {
            key.push_str(&count_key(&[identity]));
        }
        key.push_str(&count_key(parts));
        if key.len() > MAX_KEY_BYTES {
            return Err(CacheError::KeyTooLong { size: key.len() });
        }
        Ok(Self(key))
    }

    /// The encoded form backends store, at most [`MAX_KEY_BYTES`] long. It may contain any character.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A cache backend. Object safe: share one as `Arc<dyn Cache>`.
///
/// Every method reports failures; [`JsonCache`] is the layer that turns failed reads into misses.
/// Implementations must never return an entry after its lifetime.
#[async_trait]
pub trait Cache: Send + Sync {
    /// The namespace this instance reads, writes and clears.
    fn namespace(&self) -> &str;

    /// The live value stored under `key`, or `None`.
    async fn get(&self, key: &CacheKey) -> Result<Option<Vec<u8>>, CacheError>;

    /// Store `value`, replacing any previous one and its lifetime. On an error the previous value may
    /// still be there until its own lifetime ends.
    async fn set(&self, key: &CacheKey, value: &[u8], ttl: CacheTtl) -> Result<(), CacheError>;

    /// Remove `key`; removing an absent key succeeds. **On an error the entry may survive**, and be served,
    /// until its lifetime ends: that is the bound on staleness, so choose lifetimes accordingly.
    async fn delete(&self, key: &CacheKey) -> Result<(), CacheError>;

    /// Remove every entry of this namespace and nothing else. Not atomic on a shared backend: entries
    /// written meanwhile may survive, and an error can leave the namespace partly cleared.
    async fn clear(&self) -> Result<(), CacheError>;
}

#[async_trait]
impl<C: Cache + ?Sized> Cache for Arc<C> {
    fn namespace(&self) -> &str {
        (**self).namespace()
    }
    async fn get(&self, key: &CacheKey) -> Result<Option<Vec<u8>>, CacheError> {
        (**self).get(key).await
    }
    async fn set(&self, key: &CacheKey, value: &[u8], ttl: CacheTtl) -> Result<(), CacheError> {
        (**self).set(key, value, ttl).await
    }
    async fn delete(&self, key: &CacheKey) -> Result<(), CacheError> {
        (**self).delete(key).await
    }
    async fn clear(&self) -> Result<(), CacheError> {
        (**self).clear().await
    }
}

/// No `:` (the Redis separator, so `app` cannot reach into `app:2`) and no glob characters (`clear`
/// matches by prefix).
fn check_namespace(namespace: String) -> Result<String, CacheError> {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-');
    if namespace.is_empty() || namespace.len() > MAX_NAMESPACE_BYTES || !namespace.bytes().all(allowed) {
        return Err(CacheError::InvalidNamespace);
    }
    Ok(namespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_unambiguous() {
        let key = |parts: &[&str]| CacheKey::new(parts).unwrap();
        assert_ne!(key(&["a:b", "c"]), key(&["a", "b:c"]));
        assert_ne!(key(&["ab", "c"]), key(&["a", "bc"]));
        assert_ne!(key(&["a", ""]), key(&["a"]));
        assert_ne!(key(&["1:a1:b"]), key(&["a", "b"]));
        assert_ne!(key(&["a\0b"]), key(&["a", "b"]));
        assert_eq!(key(&["a", "b"]), key(&["a", "b"]));
    }

    #[test]
    fn caller_keys_separate_callers_and_never_equal_shared_keys() {
        let alice = RowCaller::new(false, 1, "alice");
        let key = |caller: &RowCaller| CacheKey::for_caller(caller, &["drafts"]).unwrap();
        assert_eq!(key(&alice), key(&alice.clone()));
        for other in [
            RowCaller::new(true, 1, "alice"),
            RowCaller::new(false, 2, "alice"),
            RowCaller::new(false, 1, "alice2"),
            RowCaller::anonymous(),
        ] {
            assert_ne!(key(&alice), key(&other), "{other:?}");
        }
        // A client that controls a part of a shared key cannot spell somebody's private key...
        let identity = caller_identity_key(&alice);
        assert_ne!(CacheKey::new(&[&identity, "drafts"]).unwrap(), key(&alice));
        // ...and a hostile username cannot absorb the parts that follow it.
        let hostile = RowCaller::new(false, 1, "a6:drafts");
        assert_ne!(
            CacheKey::for_caller(&hostile, &["x"]).unwrap(),
            CacheKey::for_caller(&RowCaller::new(false, 1, "a"), &["drafts", "x"]).unwrap()
        );
    }

    #[test]
    fn keys_are_bounded() {
        assert!(matches!(CacheKey::new(&[]), Err(CacheError::EmptyKey)));
        assert!(CacheKey::new(&[&"x".repeat(MAX_KEY_BYTES - 5)]).is_ok());
        for size in [MAX_KEY_BYTES - 4, MAX_KEY_BYTES, 10_000_000] {
            assert!(matches!(CacheKey::new(&[&"x".repeat(size)]), Err(CacheError::KeyTooLong { .. })));
        }
        // Many tiny parts: the encoding overhead counts too.
        assert!(matches!(CacheKey::new(&[""; 1000]), Err(CacheError::KeyTooLong { .. })));
    }

    #[test]
    fn lifetimes_are_bounded() {
        for bad in [
            Duration::ZERO,
            Duration::from_micros(999),
            CacheTtl::MAX + Duration::from_nanos(1),
            Duration::MAX,
        ] {
            assert!(matches!(CacheTtl::new(bad), Err(CacheError::InvalidTtl)), "{bad:?}");
        }
        assert_eq!(CacheTtl::new(CacheTtl::MAX).unwrap().get(), CacheTtl::MAX);
        assert_eq!(CacheTtl::new(Duration::from_millis(1)).unwrap().get(), Duration::from_millis(1));
        assert_eq!(CacheTtl::secs::<60>().get(), Duration::from_secs(60));
    }

    #[test]
    fn namespaces_cannot_contain_separators_or_patterns() {
        for bad in ["", "a:b", "*", "a?", "[ab]", "a b", "é", "a\n", &"n".repeat(65)] {
            assert!(matches!(check_namespace(bad.to_owned()), Err(CacheError::InvalidNamespace)), "{bad:?}");
        }
        assert!(check_namespace("My_app-2.prod".to_owned()).is_ok());
    }
}
