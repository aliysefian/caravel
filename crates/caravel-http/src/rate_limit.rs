use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A login/attempt budget, in memory ([`RateLimiter`]) or shared through Redis
/// ([`crate::RedisRateLimiter`]). Async so a shared backend can be used.
#[async_trait::async_trait]
pub trait RateLimit: Send + Sync {
    /// Record an attempt for `key`; `Err(retry_after)` once the budget is spent.
    async fn check(&self, key: &str) -> Result<(), Duration>;
    /// Forget a key, e.g. after a successful login.
    async fn reset(&self, key: &str);
}

#[async_trait::async_trait]
impl RateLimit for RateLimiter {
    async fn check(&self, key: &str) -> Result<(), Duration> {
        RateLimiter::check(self, key)
    }
    async fn reset(&self, key: &str) {
        RateLimiter::reset(self, key);
    }
}

/// In-memory sliding-window limiter. Process-local: it is *not* shared across
/// instances and resets on restart (documented limitation).
pub struct RateLimiter {
    max_attempts: usize,
    window: Duration,
    max_keys: usize,
    hits: Mutex<HashMap<String, Vec<Instant>>>,
}

impl RateLimiter {
    pub fn new(max_attempts: usize, window: Duration) -> Self {
        Self { max_attempts, window, max_keys: 10_000, hits: Mutex::default() }
    }

    /// Record an attempt for `key`. `Err(retry_after)` once the budget in the
    /// current window is spent (the rejected attempt is not recorded).
    pub fn check(&self, key: &str) -> Result<(), Duration> {
        self.check_at(key, Instant::now())
    }

    pub fn check_at(&self, key: &str, now: Instant) -> Result<(), Duration> {
        let mut map = self.hits.lock().unwrap_or_else(|p| p.into_inner());
        if map.len() >= self.max_keys && !map.contains_key(key) {
            map.retain(|_, v| v.last().is_some_and(|t| now.duration_since(*t) < self.window));
            if map.len() >= self.max_keys {
                // Memory bound hit while under attack: fail closed.
                return Err(self.window);
            }
        }
        let entry = map.entry(key.to_owned()).or_default();
        entry.retain(|t| now.duration_since(*t) < self.window);
        if entry.len() >= self.max_attempts {
            let oldest = entry[0];
            return Err(self.window.saturating_sub(now.duration_since(oldest)).max(Duration::from_secs(1)));
        }
        entry.push(now);
        Ok(())
    }

    /// Forget a key, e.g. after a successful login.
    pub fn reset(&self, key: &str) {
        self.hits.lock().unwrap_or_else(|p| p.into_inner()).remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_after_budget_and_recovers() {
        let rl = RateLimiter::new(3, Duration::from_secs(60));
        let t0 = Instant::now();
        for _ in 0..3 {
            assert!(rl.check_at("a", t0).is_ok());
        }
        assert!(rl.check_at("a", t0).is_err());
        assert!(rl.check_at("b", t0).is_ok(), "keys are independent");
        assert!(rl.check_at("a", t0 + Duration::from_secs(61)).is_ok());
    }

    #[test]
    fn reset_clears() {
        let rl = RateLimiter::new(1, Duration::from_secs(60));
        assert!(rl.check("a").is_ok());
        assert!(rl.check("a").is_err());
        rl.reset("a");
        assert!(rl.check("a").is_ok());
    }

    #[test]
    fn fails_closed_when_key_table_is_full() {
        let mut rl = RateLimiter::new(1, Duration::from_secs(60));
        rl.max_keys = 2;
        let t = Instant::now();
        assert!(rl.check_at("a", t).is_ok());
        assert!(rl.check_at("b", t).is_ok());
        assert!(rl.check_at("c", t).is_err());
    }
}
