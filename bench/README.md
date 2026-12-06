# Benchmarks

**No results are published here.** This directory is infrastructure for producing them; measured numbers belong in
`bench/results/<run>/` (gitignored by default) together with their `environment.txt`.

## What is compared

`GET /api/posts` — the newest 25 published posts as JSON — on three servers reading **the same seeded SQLite file
contents** (`seed.sh`, 10 000 rows, produced by the real blog migration):

| Target | Source | Production configuration |
|---|---|---|
| `caravel` | `examples/blog` | `cargo build --release`, `runserver` |
| `axum` | `bench/axum-baseline` | release; raw Axum + SeaORM, no admin/auth/layers |
| `django` | `bench/django` | Django 5.2, DEBUG off, no middleware, gunicorn sync workers = server CPUs, persistent DB connections |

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
```
Needs `taskset`, `sqlite3`, `python3` (venv created automatically for Django), Rust. Output: `bench/results/<UTC time>/`
with `environment.txt`, per-rep `*.oha.json` and `*.resources.json`, `summary.md`.

## Interpreting

Compare only within one run on one machine; look at the min–max spread across repetitions; report the
`environment.txt` with any number. Use a quiet machine, performance CPU governor, and more connection counts than one
before drawing conclusions. A 3-second validation run of this harness produced results that are *not understood*
(see `docs/known-issues.md`) — don't treat the harness as validated for performance claims until that is explained.
