# Benchmarks

**No results are published here.** This directory is infrastructure for producing them; measured numbers belong in
`bench/results/<run>/` (gitignored by default) together with their `environment.txt`.

## What is compared

Two anonymous read endpoints on three servers reading **the same seeded SQLite file contents** (`seed.sh`, 10 000 rows,
produced by the real blog migration):

* `--path /api/posts` (default): the newest 25 published posts as a bare JSON array (one query);
* `--path '/api/v1/posts?page_size=25'`: **the REST endpoint**: the same rows inside the paginated envelope
  (`count`, `page`, `page_size`, `total_pages`, `next`, `previous`, `results`), published posts only for anonymous callers, `page_size` ≤ 100,
  a COUNT and a page query per request. The three implementations are *equivalent by construction and by check*: `run.sh` prints a hash of
  the body per target and they must match.

| Target | Source | Production configuration |
|---|---|---|
| `caravel` | `examples/blog` | `cargo build --release`, `runserver`; the REST path is `caravel-rest`'s ViewSet (authenticator, scoping, allowlisted query parsing, Problem Details, base layers all active) |
| `axum` | `bench/axum-baseline` | release; raw Axum + SeaORM; hand-written query parsing, bounds checks, count + page queries; no auth/layers/error format |
| `django` | `bench/django` | Django 5.2 + Django REST framework 3.18 (`ListAPIView`, `PageNumberPagination`, `AllowAny`, JSON renderer only, default authentication classes), DEBUG off, no middleware, gunicorn sync workers = server CPUs, persistent DB connections |

**Pool size.** SeaORM opens **one** SQLite connection unless told otherwise, which serializes all database access in the Rust
servers; Django's workers each hold their own. `--db-connections N` sets the Rust targets' pool (`--db-max-connections` /
`CARAVEL_DB_MAX_CONNECTIONS` on the blog, `DB_MAX_CONNECTIONS` on the baseline) and is recorded in `environment.txt`. Use `N` equal to the
server CPU count for an equal-parallelism comparison, and always say which you used.

`run.sh` asserts that all three return the same body (it prints a hash of the 25 rows) and prints it per target.

Scope note: the admin API requires authentication + CSRF and has no Django/raw-Axum equivalent, so it is **not**
compared yet (listed in the roadmap). The public endpoint was added to the blog solely to allow an equivalent comparison.

## Fairness rules enforced by `run.sh`

* identical data; each target gets its own copy of the database file
* server pinned to one CPU set (`--server-cpus`), load generator pinned to a disjoint set (`--load-cpus`)
* release/production builds only; warm-up run discarded; N repetitions; raw `oha` JSON kept
* error accounting separates real failures from requests merely in flight when the deadline hit
* memory (peak RSS) and CPU (% of one core, process tree) sampled from `/proc` every 0.5 s (`sample.py`)

## Run

```bash
cargo install oha --locked        # load generator
bench/run.sh --duration 15 --connections 64 --reps 3 --server-cpus 0-3 --load-cpus 4-5
# the REST comparison, Rust pools sized like Django's 4 workers:
bench/run.sh --path '/api/v1/posts?page_size=25' --db-connections 4 --duration 10 --reps 3 --server-cpus 0-3 --load-cpus 4-5
bench/query-counts.sh             # SQL statements per request in each stack (their own instrumentation)
```
Needs `taskset`, `sqlite3`, `python3` (venv created automatically for Django), Rust. Output: `bench/results/<UTC time>/`
with `environment.txt`, per-rep `*.oha.json` and `*.resources.json`, `summary.md`.

## Measured: the REST list endpoint (2026-12-08)

One machine, one session; the host also runs unrelated containers, so treat the numbers as indicative of *this* setup only.
aarch64 Linux 6.17 (20 cores; server pinned to CPUs 0–3, `oha` to 4–5), Rust 1.100.1, Python 3.12.3, Django 5.2.20, DRF 3.18.3, SQLite file with
10 000 rows (7 500 published), 64 connections, 10 s × 3 repetitions after a 5 s warm-up, no errors in any run. Raw output and
`environment.txt` are in `bench/results/<run>/` (not committed). Reproduce with the commands above.

| Rust pool | target | req/s (median, min–max) | p50 ms | p95 ms | p99 ms | peak RSS MB | mean CPU % |
|---|---|---:|---:|---:|---:|---:|---:|
| default (1 SQLite connection) | caravel-rest | 450 (442–454) | 143.5 | 153.4 | 154.8 | 23 | 89 |
| default (1 SQLite connection) | raw Axum | 461 (454–464) | 140.8 | 152.3 | 155.3 | 13 | 88 |
| — | Django + DRF (4 workers) | 1 109 (1 106–1 111) | 57.8 | 59.1 | 64.6 | 219 | 394 |
| 4 connections | caravel-rest | 1 534 (1 531–1 543) | 41.7 | 45.6 | 47.3 | 28 | 307 |
| 4 connections | raw Axum | 1 571 (1 570–1 578) | 40.7 | 44.5 | 46.4 | 21 | 305 |
| — | Django + DRF (4 workers) | 1 114 (1 105–1 115) | 57.5 | 59.0 | 65.7 | 219 | 393 |

SQL statements per request (`bench/query-counts.sh`): **2** (COUNT + page) in all three; the REST framework adds no queries for anonymous
callers (an authenticated list adds the session lookup: 3 fixed statements, independent of page size; tested in `examples/blog/tests/rest.rs`).

What these numbers do and do not say:

* With equal database parallelism, `caravel-rest` was **~2.4 % behind hand-written Axum** (1 534 vs 1 571 req/s) on this endpoint, i.e. the
  framework's own cost here is small; and **~38 % above DRF** (1 534 vs 1 114 req/s) while using less CPU (≈307 % vs ≈393 % of a core). The dominant cost in all three is the unindexed `COUNT(*)` over the table.
* With SeaORM's default single SQLite connection, both Rust servers are *below* Django because they run one query at a time on one core. That
  was the unexplained anomaly recorded in `docs/known-issues.md`; it is a configuration effect, not a framework one.
* **Not measured:** authenticated requests (the three stacks have different session stores, so an equivalent comparison needs more
  work), writes, retrieve/detail, other table sizes, PostgreSQL, other core counts, long-duration stability, TLS. No claim is made about them.

## Interpreting

Compare only within one run on one machine; look at the min–max spread across repetitions; report the
`environment.txt` with any number. Use a quiet machine, performance CPU governor, and more connection counts than one
before drawing conclusions. The earlier unexplained Rust-below-Django result is explained (single SQLite connection, see
above); other surprises should still be investigated before being reported.
