#!/usr/bin/env bash
# SQL statements executed by ONE `GET /api/v1/posts?page_size=25` (anonymous) in each target, each measured with
# that stack's own instrumentation (there is no common hook across Rust and Python):
#   caravel       SeaORM metric callback in examples/blog/tests/rest.rs
#   axum          SeaORM metric callback in bench/axum-baseline (unit test)
#   django + DRF  CaptureQueriesContext (bench/django/count_queries.py)
# usage: bench/query-counts.sh
set -euo pipefail
cd "$(dirname "$0")/.."
cargo test -q -p blog --test rest query_count -- --nocapture 2>&1 | grep '^QUERIES' || { echo "caravel query count missing" >&2; exit 1; }
(cd bench/axum-baseline && cargo test -q -- --nocapture 2>&1 | grep '^QUERIES') || { echo "axum query count missing" >&2; exit 1; }
WORK="$(mktemp -d)"; trap 'rm -rf "$WORK"' EXIT
cargo build -q --release -p blog
bench/seed.sh target/release/blog "$WORK/q.sqlite3" 1000 >/dev/null
(cd bench/django && BENCH_DB_PATH="$WORK/q.sqlite3" .venv/bin/python count_queries.py)
