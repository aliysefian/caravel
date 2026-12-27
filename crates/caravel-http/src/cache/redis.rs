use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use redis::FromRedisValue;

use super::{Cache, CacheError, CacheKey, CacheTtl, DEFAULT_MAX_VALUE_BYTES, check_namespace};
use crate::redis_connection::{RedisConnection, is_about_the_command};

/// Limit on one round trip including connecting. Longer than the connection's own 1 s response timeout,
/// which has to fire first: it is what makes the connection manager replace a connection that went silent.
const OPERATION_TIMEOUT: Duration = Duration::from_millis(1500);

/// After a failure, reads and writes fail at once for this long instead of each waiting for a timeout.
const COOLDOWN: Duration = Duration::from_secs(1);

/// First byte of every stored value. It tells an empty value from a missing key (`GETRANGE` answers both
/// with an empty string) and our values from anything else.
const FORMAT: u8 = b'1';

/// Keys per `SCAN` step while clearing.
const SCAN_COUNT: usize = 500;

/// Cache shared through Redis. Keys are `caravel-cache:<namespace>:<key>`, and every entry has a Redis
/// expiry. Needs a single-node (not clustered) Redis 4 or newer.
///
/// `rediss://` connects with TLS exactly as [`RedisRateLimiter`](crate::RedisRateLimiter) does. When Redis
/// is unreachable an operation fails within about 1.5 s, and for a second after that reads and writes fail
/// immediately ([`CacheError::Suspended`]). `delete` and `clear` are always attempted, because skipping
/// them would keep stale data alive.
pub struct RedisCache {
    namespace: String,
    prefix: String,
    max_value_bytes: usize,
    conn: RedisConnection,
    /// Set while the last attempt failed: when the next one is allowed.
    retry_at: Mutex<Option<Instant>>,
}

impl RedisCache {
    /// The connection is opened on first use, so this never blocks and does not fail on an unreachable
    /// server. Give each application (and environment) sharing a Redis its own `namespace`.
    pub fn new(url: &str, namespace: impl Into<String>) -> Result<Self, CacheError> {
        let namespace = check_namespace(namespace.into())?;
        Ok(Self {
            prefix: format!("caravel-cache:{namespace}:"),
            namespace,
            max_value_bytes: DEFAULT_MAX_VALUE_BYTES,
            // The library's error is dropped on purpose: the URL usually contains a password.
            conn: RedisConnection::new(redis::Client::open(url).map_err(|_| CacheError::InvalidUrl)?),
            retry_at: Mutex::new(None),
        })
    }

    /// Refuse values longer than `max` bytes. Larger values already in Redis (written by an instance with a
    /// higher limit) are not downloaded: they read as a miss.
    pub fn with_max_value_bytes(mut self, max: usize) -> Self {
        self.max_value_bytes = max;
        self
    }

    fn redis_key(&self, key: &CacheKey) -> String {
        format!("{}{}", self.prefix, key.as_str())
    }

    /// Whether to try Redis. After the cooldown one caller goes first; the others keep failing fast until
    /// it succeeds.
    fn may_try(&self) -> bool {
        let mut retry_at = self.retry_at.lock().expect("cache cooldown mutex not poisoned");
        let now = Instant::now();
        match *retry_at {
            None => true,
            Some(at) if now < at => false,
            Some(_) => {
                *retry_at = Some(now + COOLDOWN);
                true
            }
        }
    }

    fn set_healthy(&self, healthy: bool) {
        *self.retry_at.lock().expect("cache cooldown mutex not poisoned") =
            (!healthy).then(|| Instant::now() + COOLDOWN);
    }

    /// Run a command that is skipped during the cooldown.
    async fn run<T: FromRedisValue>(&self, cmd: &redis::Cmd) -> Result<T, CacheError> {
        if self.may_try() { self.run_always(cmd).await } else { Err(CacheError::Suspended) }
    }

    async fn run_always<T: FromRedisValue>(&self, cmd: &redis::Cmd) -> Result<T, CacheError> {
        let result = match tokio::time::timeout(OPERATION_TIMEOUT, self.attempt(cmd)).await {
            Ok(result) => result,
            Err(_) => {
                self.set_healthy(false);
                return Err(CacheError::Backend("timed out".to_owned()));
            }
        };
        self.set_healthy(result.as_ref().err().is_none_or(is_about_the_command));
        result.map_err(|e| CacheError::Backend(describe(&e)))
    }

    async fn attempt<T: FromRedisValue>(&self, cmd: &redis::Cmd) -> Result<T, redis::RedisError> {
        let mut conn = self.conn.get().await?;
        let mut result = cmd.query_async(&mut conn).await;
        // An idle connection closed by the server is only noticed when it is used. The manager reconnects by
        // itself, so ask once more; every command used here can safely run twice.
        if result.as_ref().is_err_and(|e: &redis::RedisError| e.is_connection_dropped() && !e.is_timeout()) {
            result = cmd.query_async(&mut conn).await;
        }
        if let Err(e) = &result {
            self.conn.discard_if_refused(e).await;
        }
        result
    }
}

/// Safe to log and to show in an error: server replies can quote command arguments (keys, values), so only
/// their code is kept.
fn describe(e: &redis::RedisError) -> String {
    if e.is_io_error() {
        return e.to_string();
    }
    match e.code() {
        Some(code) => format!("Redis answered {code}"),
        None => e.category().to_owned(),
    }
}

impl std::fmt::Debug for RedisCache {
    /// Without the client, whose URL can contain a password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisCache").field("namespace", &self.namespace).finish_non_exhaustive()
    }
}

#[async_trait]
impl Cache for RedisCache {
    fn namespace(&self) -> &str {
        &self.namespace
    }

    async fn get(&self, key: &CacheKey) -> Result<Option<Vec<u8>>, CacheError> {
        // One byte more than allowed (after the format byte), to notice oversized values without
        // downloading them.
        let mut cmd = redis::cmd("GETRANGE");
        cmd.arg(self.redis_key(key)).arg(0).arg(self.max_value_bytes.saturating_add(1));
        let mut stored: Vec<u8> = self.run(&cmd).await?;
        if stored.is_empty() {
            return Ok(None);
        }
        if stored[0] != FORMAT || stored.len() - 1 > self.max_value_bytes {
            tracing::debug!(namespace = %self.namespace, "ignoring a foreign or oversized cache entry");
            return Ok(None);
        }
        stored.remove(0);
        Ok(Some(stored))
    }

    async fn set(&self, key: &CacheKey, value: &[u8], ttl: CacheTtl) -> Result<(), CacheError> {
        if value.len() > self.max_value_bytes {
            return Err(CacheError::ValueTooLarge { size: value.len(), max: self.max_value_bytes });
        }
        let mut stored = Vec::with_capacity(value.len() + 1);
        stored.push(FORMAT);
        stored.extend_from_slice(value);
        let mut cmd = redis::cmd("SET");
        cmd.arg(self.redis_key(key)).arg(stored).arg("PX").arg(ttl.get().as_millis() as u64);
        self.run(&cmd).await
    }

    async fn delete(&self, key: &CacheKey) -> Result<(), CacheError> {
        self.run_always::<i64>(redis::cmd("UNLINK").arg(self.redis_key(key))).await.map(drop)
    }

    async fn clear(&self) -> Result<(), CacheError> {
        // `SCAN`, never `KEYS`: it does not block other clients. The namespace has no glob characters.
        let pattern = format!("{}*", self.prefix);
        let mut cursor = 0u64;
        loop {
            let mut scan = redis::cmd("SCAN");
            scan.arg(cursor).arg("MATCH").arg(&pattern).arg("COUNT").arg(SCAN_COUNT);
            let (next, keys): (u64, Vec<Vec<u8>>) = self.run_always(&scan).await?;
            if !keys.is_empty() {
                self.run_always::<i64>(redis::cmd("UNLINK").arg(keys)).await?;
            }
            if next == 0 {
                return Ok(());
            }
            cursor = next;
        }
    }
}
