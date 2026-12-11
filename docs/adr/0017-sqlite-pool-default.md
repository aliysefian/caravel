# ADR-0017: Keep one SQLite connection by default

**Status:** Accepted

## Context

SeaORM defaults to one pooled connection for a SQLite file. The read-only REST list benchmark
measured much higher throughput with four connections, but that does not establish a safe default
for applications with concurrent writes. SQLite still has a single writer, and changing the pool
globally can increase lock contention. In-memory databases also require one connection: separate
connections otherwise see separate databases.

## Decision

Keep the current SQLite default of one connection. Applications with a measured read-heavy load can
set `--db-max-connections N` / `CARAVEL_DB_MAX_CONNECTIONS` or call `connect_with_pool` explicitly.
Keep in-memory databases at one connection regardless of that setting. Do not silently tune the
default based on the workload. Revisit after measuring realistic concurrent reads *and* writes.

## Verification

The repository's earlier read-only benchmark compared one and four connections (see
`bench/README.md`). The chosen one-connection default was rerun on 2026-12-11 with
`bench/run.sh --duration 10 --reps 3 --path '/api/v1/posts?page_size=25'`; its machine details,
raw observations and results are in `bench/results/20261211T041404Z/` and summarized in
`bench/README.md`. No write-throughput claim is made from read-only numbers.
