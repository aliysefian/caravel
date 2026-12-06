# ADR-0012: Redis for shared login rate limiting

**Status:** Accepted

## Problem
The login rate limiter lived in one process's memory. Behind several instances an attacker gets the budget *per instance*.
(Sessions were already shared, since they live in the database.)

## Decision
* A `RateLimit` trait (async) with two implementations: the existing in-memory `RateLimiter`, and `RedisRateLimiter`.
* Enabled by `--redis-url` / `REDIS_URL` (CLI) or `AdminConfig::redis_url`; keys are namespaced by `redis_prefix`
  (default `caravel`) so applications can share a Redis.
* **Algorithm:** a sliding window in a sorted set, evaluated by one Lua script, so check-and-record is atomic, and it uses
  *Redis's* clock, so instances with skewed clocks agree. Keys expire with the window (no unbounded growth).
* **Failure mode:** if Redis is unreachable the limiter logs a warning and uses a per-process limiter. It neither fails open
  (no limit) nor locks everyone out. Connection and response timeouts are 1 s with one retry, so an outage costs a login at
  most about a second; the first version blocked for ~40 s per attempt until the timeouts were bounded.
* The `redis` crate is used without TLS features: `rediss://` is **not supported yet**. Use a private network or a tunnel.

## Evidence
Real Redis: budget enforced, keys independent, `reset`, sliding window expiry, TTL present, **two instances share one budget**,
**60 concurrent attempts across two instances allow exactly 10**, unreachable Redis degrades safely and quickly. At the
application level, two routers with separate databases share one login budget (`blog/tests/redis.rs`).

## Not done
Redis is *not* used as a session store or cache; sessions stay in the database (durable, shared, revocable).
