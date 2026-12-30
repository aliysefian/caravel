# Benchmarks

Only measured results with their environment details appear below. Raw run data stays in
`bench/results/<run>/` (gitignored by default) together with its `environment.txt`.

## What is compared

Two anonymous read endpoints on three servers reading **the same seeded SQLite file contents** (`seed.sh`, 10 000 rows,
produced by the real blog migration):

* `--path /api/posts` (default): the newest 25 published posts as a bare JSON array (one query);
* `--path '/api/v1/posts?page_size=25'`: **the REST endpoint**: the same rows inside the paginated envelope
  (`count`, `page`, `page_size`, `total_pages`, `next`, `previous`, `results`), published posts only for anonymous callers, `page_size` ≤ 100,
  a COUNT and a page query per request — the COUNT is cached (M6-06, 1 s TTL), so warm repeats of the same query shape skip it.
  The three implementations are *equivalent by construction and by check*: `run.sh` prints a hash of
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

The public endpoint was added to the blog solely to allow an equivalent comparison. The signed-in admin is compared by a script of
its own, `admin.sh` ([below](#the-admin-against-the-django-admin-2026-12-29)).

## The admin against the Django admin (2026-12-29)

`bench/admin.sh` signs in to both admins as a superuser and measures the same two operations on the same table (schema from the
blog's migrations, 10 000 posts): **list**, the first 25 posts with the total, and **create**, one new post with its audit entry in one
transaction. It checks that both show the same 25 records and total, and that every successful create wrote exactly one post
and one audit row.

**The operations are equivalent, the responses are not.** Caravel answers with JSON that its browser application renders; Django
renders the finished HTML page on the server. This is what each admin really does, but part of the list difference is work that
Caravel leaves to the browser. Caravel also reuses the total for up to one second instead of counting for each request.

aarch64 Linux 6.17, server pinned to four 3.9 GHz cores, load generator to two others, 16 connections, 3 repetitions of 8 s after
a warm-up, no unexpected answers. Django 5.2.20 with four gunicorn sync workers, persistent connections, WAL and immediate
transactions on SQLite; `show_full_result_count` off, so it counts once per list. Median requests per second (min–max), and the
95th percentile of the response time:

| Database | Target | List, req/s | p95 ms | Create, req/s | p95 ms |
|---|---|---:|---:|---:|---:|
| [PostgreSQL 17](measurements/20261229-admin-postgres.txt) | Caravel, 4 connections | 2,582 (2,579–2,589) | 7 | 905 (885–916) | 24 |
| | Django | 589 (585–595) | 30 | 915 (913–924) | 19 |
| [SQLite](measurements/20261229-admin-sqlite-pool1.txt) | Caravel, 1 connection (default) | 1,790 (1,778–1,883) | 25 | 222 (222–227) | 85 |
| | Django | 560 (560–561) | 29 | 414 (412–417) | 65 |
| [SQLite](measurements/20261229-admin-sqlite-pool4.txt) | Caravel, 4 connections | 6,682 (6,460–6,704) | 3 | 239 (228–242) | 80 |
| | Django | 431 (430–432) | 46 | 414 (412–415) | 55 |
| [SQLite](measurements/20261229-admin-sqlite-pool4-fdatasync.txt) | Caravel, 4 connections, `fdatasync` build | 6,422 (6,404–6,448) | 3 | 563 (523–564) | 39 |
| | Django | 430 (428–431) | 46 | 413 (408–416) | 66 |

* **Creates are limited by the disk, not by either framework.** On PostgreSQL they are level, although Caravel's process used 33 % of a
  core and Django's 147 %.
* **On SQLite, Caravel creates fewer records per second than Django in a normal build.** Both wait for the disk once per
  transaction, but the SQLite compiled into Caravel calls `fsync` and the system SQLite that Python uses calls `fdatasync`. On this disk
  a sync took 4.5 ms and 1.3 ms. Building with `LIBSQLITE3_FLAGS=-DHAVE_FDATASYNC=1` (Linux) removes the difference.
* Peak memory was 26–36 MB for Caravel and 214–252 MB for Django's five processes.
* The host also runs unrelated programs (load average 4–6 of 20 cores). Django's SQLite list varied between runs (560 and 430), so
  compare within one run only. Not measured: updates, deletes, filters and search, larger tables, longer runs, other core counts.

```bash
cargo build --release -p blog
bench/admin.sh --database sqlite --server-cpus 0-3 --load-cpus 4-5
BENCH_POSTGRES_URL=postgres://user:password@127.0.0.1/db bench/admin.sh --database postgres
```

## Authenticated REST measurements (Caravel only, 2026-12-11)

`bench/run.sh --auth --path PATH --duration 3 --reps 2 --connections 8` measures the real blog
REST API with a generated superuser session and CSRF header. `PATH` is one of
`'/api/v1/posts?page_size=25'` (list), `'/api/v1/posts/1'` (retrieve), `'/api/v1/posts'` (POST create),
`'/admin/api/models/posts/export?format=csv'` (CSV export) or `'/admin/api/models/posts?q=Post&per_page=25'` (FTS search).
The harness seeds a fresh SQLite database for each mode and
stores raw `oha` output and sampled process resources in the ignored `bench/results/<run>/` folder.

| Authenticated operation | req/s median (min–max) | p50 ms | p95 ms | p99 ms | non-2xx/error % | Environment |
|---|---:|---:|---:|---:|---:|---|
| List (count + 25 rows) | 235 (233–238) | 32.84 | 41.17 | 47.50 | 0 | [list](measurements/20261211-auth-list.txt) |
| Retrieve (id 1) | 1,296 (1,284–1,307) | 5.77 | 8.72 | 10.76 | 0 | [retrieve](measurements/20261211-auth-retrieve.txt) |
| Create (POST) | 232 (226–239) | 33.49 | 40.10 | 101.78 | 0 | [create](measurements/20261211-auth-create.txt) |

Each operation had two 3-second repetitions after a discarded 1-second warm-up with eight concurrent
clients and the unchanged single-connection SQLite pool. The harness counted 16 requests aborted at its
deadline per operation, with no non-2xx responses. These short runs verify the path and provide local
measurements, not a cross-framework comparison or long-duration capacity estimate. The environment files
record the toolchain, hardware, path and run settings; raw samples remain in the local results folder.

## Measured: M6-06 performance work (2026-12-24)

Before/after on the same host, matched parameters (`--duration 15 --connections 64`, SQLite file, 10 000 rows,
default single-connection pool unless noted). Baseline runs: `bench/results/20261223T230623Z-auth-list`,
`20261224T102845Z-auth-export`, `20261224T102425Z-auth-fts`, `20261223T225605Z` (unauth). After-runs:
`20261224T121421Z-auth-list` and `20261224T122834Z-auth-list` (two matched repeats),
`20261224T121514Z-auth-export`, `20261224T122210Z-auth-export` (pool 8),
`20261224T122523Z-auth-export` (old code, pool 8), `20261224T121640Z-auth-fts`, `20261224T122927Z` (unauth).
Mismatched-parameter runs (`20261224T121252Z`, `20261224T121314Z`, 5 s × 8 connections) are kept for reference only.

| Authenticated case (64 connections) | before | after | notes |
|---|---|---|---|
| REST list (`/api/v1/posts?page_size=25`) | 281 req/s, p50 230 ms | **1,284–1,314 req/s, p50 ≈ 44 ms** | count cache: warm repeats skip the O(N) COUNT |
| CSV export (pool = 1) | 29 req/s, RSS 86 MB | 23 req/s, **RSS 27 MB** | streaming holds a pool slot for the body |
| CSV export (pool = 8) | 36 req/s, RSS 205 MB | **40 req/s, RSS 43 MB** | streaming wins once the pool has slack |
| FTS search (`q=Post`) | 1,843 req/s | 1,830 req/s | ranking is the functional gain, not throughput |

Unauthenticated `/api/posts` (the hand-written blog route, unchanged code): 2,498 → 2,375 req/s — within run-to-run
drift; raw Axum moved 2,821 → 2,490 across the same two runs. The export rows are the honest trade: bounded memory
everywhere, a slight throughput cost at pool=1, a gain at pool≥2 — see `docs/known-issues.md`.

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

### Chosen-default rerun (2026-12-11)

`bench/run.sh --duration 10 --reps 3 --path '/api/v1/posts?page_size=25'` reran the read-only
comparison with the **unchanged one-connection SQLite default** (ADR-0017). On x86_64 Linux 6.8,
16 logical CPUs (Xeon Gold 6138), server CPUs 0–3, load CPUs 4–5, 64 client connections,
10 000 rows and three 10-second repetitions after warm-up:

| Target | req/s (median, min–max) | p50 ms | p95 ms | p99 ms | non-2xx/error % | peak RSS MB |
|---|---:|---:|---:|---:|---:|---:|
| Caravel REST | 262 (256–262) | 246.47 | 262.59 | 277.16 | 0 | 25 |
| raw Axum | 269 (256–269) | 239.79 | 256.71 | 260.39 | 0 | 13 |
| Django + DRF | 707 (682–708) | 90.41 | 98.37 | 104.17 | 0 | 220 |

Full environment, unmodified `oha` output and per-repetition resource samples are in the local
`bench/results/20261211T041404Z/` directory (ignored by Git). The harness reported 192 requests
aborted at its deadline for each target, with no non-2xx responses; use its raw data to interpret
the cutoff. These observations are from this host and run only, not a cross-run speed comparison.

### Earlier pool comparison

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

SQL statements per request (`bench/query-counts.sh`): **2** (COUNT + page) in all three; caravel's COUNT is cached (M6-06),
so a warm repeat of the same query shape is **1** — pinned in `examples/blog/tests/rest.rs` and
`crates/caravel-rest/tests/related.rs`. The REST framework adds no queries for anonymous
callers (an authenticated list adds the session lookup: 3 fixed statements, independent of page size).

What these numbers do and do not say:

* With equal database parallelism, `caravel-rest` was **~2.4 % behind hand-written Axum** (1 534 vs 1 571 req/s) on this endpoint, i.e. the
  framework's own cost here is small; and **~38 % above DRF** (1 534 vs 1 114 req/s) while using less CPU (≈307 % vs ≈393 % of a core). The dominant cost in all three is the unindexed `COUNT(*)` over the table.
* With SeaORM's default single SQLite connection, both Rust servers are *below* Django because they run one query at a time on one core. That
  was the unexplained anomaly recorded in `docs/known-issues.md`; it is a configuration effect, not a framework one.
* **Not measured in this comparison:** authenticated requests and writes (the admin comparison above has them), retrieve/detail, other table sizes, PostgreSQL, other core counts, long-duration
  stability, TLS. The Caravel-only authenticated measurements above do not establish equivalence with the other stacks.

## Interpreting

Compare only within one run on one machine; look at the min–max spread across repetitions; report the
`environment.txt` with any number. Use a quiet machine, performance CPU governor, and more connection counts than one
before drawing conclusions. The earlier unexplained Rust-below-Django result is explained (single SQLite connection, see
above); other surprises should still be investigated before being reported.
