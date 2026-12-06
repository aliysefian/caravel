use std::time::Duration;

use async_trait::async_trait;
use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use tokio::sync::OnceCell;

use crate::{RateLimit, RateLimiter, random_token};

/// Sliding window in a sorted set, evaluated atomically inside Redis using Redis's own clock, so several
/// application instances (with different system clocks) share one budget. Returns `0` when the attempt is
/// allowed and recorded, otherwise the milliseconds until the oldest recorded attempt leaves the window.
const SLIDING_WINDOW: &str = r#"
local key = KEYS[1]
local window_ms = tonumber(ARGV[1])
local max = tonumber(ARGV[2])
local member = ARGV[3]
local t = redis.call('TIME')
local now_ms = t[1] * 1000 + math.floor(t[2] / 1000)
redis.call('ZREMRANGEBYSCORE', key, '-inf', now_ms - window_ms)
if redis.call('ZCARD', key) >= max then
  local oldest = redis.call('ZRANGE', key, 0, 0, 'WITHSCORES')
  return math.max(1, window_ms - (now_ms - tonumber(oldest[2])))
end
redis.call('ZADD', key, now_ms, member)
redis.call('PEXPIRE', key, window_ms)
return 0
"#;

/// Login rate limiter shared through Redis, for deployments that run more than one instance.
///
/// If Redis cannot be reached the limiter does **not** open up and does not lock everyone out: it logs a
/// warning and falls back to a per-process limiter, which is weaker (the budget is no longer shared) but
/// still bounds guessing.
pub struct RedisRateLimiter {
    client: redis::Client,
    conn: OnceCell<ConnectionManager>,
    prefix: String,
    max_attempts: usize,
    window: Duration,
    script: redis::Script,
    fallback: RateLimiter,
}

impl RedisRateLimiter {
    /// `prefix` namespaces the keys (`<prefix>:<key>`); give each budget its own. The connection is opened
    /// lazily on first use, so constructing this never blocks and never fails on an unreachable server.
    pub fn new(
        url: &str,
        prefix: impl Into<String>,
        max_attempts: usize,
        window: Duration,
    ) -> Result<Self, redis::RedisError> {
        Ok(Self {
            client: redis::Client::open(url)?,
            conn: OnceCell::new(),
            prefix: prefix.into(),
            max_attempts,
            window,
            script: redis::Script::new(SLIDING_WINDOW),
            fallback: RateLimiter::new(max_attempts, window),
        })
    }

    async fn connection(&self) -> Result<ConnectionManager, redis::RedisError> {
        // A login must never hang on a dead Redis: fail fast (one short attempt, 1 s timeouts) and let the
        // caller use the per-process fallback.
        let config = ConnectionManagerConfig::new()
            .set_number_of_retries(1)
            .set_connection_timeout(Some(Duration::from_secs(1)))
            .set_response_timeout(Some(Duration::from_secs(1)));
        self.conn
            .get_or_try_init(|| ConnectionManager::new_with_config(self.client.clone(), config))
            .await
            .cloned()
    }

    fn redis_key(&self, key: &str) -> String {
        format!("{}:{key}", self.prefix)
    }
}

#[async_trait]
impl RateLimit for RedisRateLimiter {
    async fn check(&self, key: &str) -> Result<(), Duration> {
        let attempt = async {
            let mut conn = self.connection().await?;
            let retry_ms: i64 = self
                .script
                .key(self.redis_key(key))
                .arg(self.window.as_millis() as u64)
                .arg(self.max_attempts as u64)
                .arg(random_token())
                .invoke_async(&mut conn)
                .await?;
            Ok::<_, redis::RedisError>(retry_ms)
        };
        match attempt.await {
            Ok(0) => Ok(()),
            Ok(ms) => Err(Duration::from_millis(ms.max(1000) as u64)),
            Err(e) => {
                tracing::warn!(error = %e, "Redis rate limiter unavailable; using the per-process fallback");
                RateLimiter::check(&self.fallback, key)
            }
        }
    }

    async fn reset(&self, key: &str) {
        let result: Result<(), redis::RedisError> = async {
            let mut conn = self.connection().await?;
            redis::cmd("DEL").arg(self.redis_key(key)).query_async::<()>(&mut conn).await
        }
        .await;
        if let Err(e) = result {
            tracing::warn!(error = %e, "Redis rate limiter unavailable during reset");
        }
        self.fallback.reset(key);
    }
}
