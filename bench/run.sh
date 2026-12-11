#!/usr/bin/env bash
# Reproducible comparison of one read endpoint across: Caravel (blog example), raw Axum, Django (+ DRF for /api/v1).
#
# Fairness rules enforced here (see bench/README.md):
#  * same SQLite file contents (seed.sh), copied per target so none benefits from a warm file cache of another
#  * same CPU set for server (taskset) and a disjoint set for the load generator
#  * release / production configurations only
#  * warm-up run discarded; N measured repetitions; raw tool output kept
#  * error counts are reported, never hidden
#
# usage: bench/run.sh [--duration 15] [--connections 64] [--reps 3] [--server-cpus 0-3] [--load-cpus 4-5]
#                     [--path /api/posts | /api/v1/posts?page_size=25] [--db-connections N]
set -euo pipefail
cd "$(dirname "$0")/.."

for arg in "$@"; do
  if [ "$arg" = --auth ]; then
    exec bench/authenticated.sh "$@"
  fi
done

DURATION=15; CONNS=64; REPS=3; SERVER_CPUS="0-3"; LOAD_CPUS="4-5"; ROWS=10000; URL_PATH="/api/posts"; DB_CONNS=""
while [ $# -gt 0 ]; do
  case "$1" in
    --duration) DURATION="$2"; shift 2;;
    --connections) CONNS="$2"; shift 2;;
    --reps) REPS="$2"; shift 2;;
    --server-cpus) SERVER_CPUS="$2"; shift 2;;
    --load-cpus) LOAD_CPUS="$2"; shift 2;;
    --rows) ROWS="$2"; shift 2;;
    --path) URL_PATH="$2"; shift 2;;
    --db-connections) DB_CONNS="$2"; shift 2;;
    *) echo "unknown arg $1" >&2; exit 2;;
  esac
done

[ -z "$DB_CONNS" ] || export CARAVEL_DB_MAX_CONNECTIONS="$DB_CONNS" DB_MAX_CONNECTIONS="$DB_CONNS"   # Rust targets only; Django scales by workers
need() { command -v "$1" >/dev/null 2>&1 || { echo "missing required tool: $1 ($2)" >&2; exit 1; }; }
need oha "cargo install oha"; need taskset "util-linux"; need sqlite3 "sqlite3"; need python3 "python3"
nproc_server=$(python3 -c "
import sys
n=0
for part in '$SERVER_CPUS'.split(','):
    a,_,b=part.partition('-'); n+=int(b or a)-int(a)+1
print(n)")

OUT="bench/results/$(date -u +%Y%m%dT%H%M%SZ)"
mkdir -p "$OUT"; OUT="$(realpath "$OUT")"
WORK="$(mktemp -d)"; trap 'kill $(jobs -p) 2>/dev/null || true; rm -rf "$WORK"' EXIT

echo "== building release binaries"
cargo build --release -p blog
(cd bench/axum-baseline && cargo build --release)
BLOG=target/release/blog; AXUM=bench/axum-baseline/target/release/axum-baseline

if [ ! -d bench/django/.venv ]; then
  python3 -m venv bench/django/.venv
  bench/django/.venv/bin/pip install -q -r bench/django/requirements.txt
fi

bench/seed.sh "$BLOG" "$WORK/master.sqlite3" "$ROWS" >/dev/null

{
  echo "date_utc: $(date -u +%FT%TZ)"
  echo "git: $(git rev-parse HEAD 2>/dev/null || echo none) $(git status --porcelain 2>/dev/null | wc -l) dirty files"
  echo "kernel: $(uname -srm)"
  echo "cpu: $(lscpu | grep -E 'Model name|^CPU\(s\)' | tr '\n' ';')"
  echo "mem_kb: $(awk '/MemTotal/{print $2}' /proc/meminfo)"
  echo "rustc: $(rustc --version)"; echo "python: $(python3 --version)"
  echo "django: $(bench/django/.venv/bin/python -c 'import django;print(django.__version__)')"
  echo "drf: $(bench/django/.venv/bin/python -c 'import rest_framework;print(rest_framework.VERSION)' 2>/dev/null || echo not-installed)"
  echo "params: duration=$DURATION connections=$CONNS reps=$REPS rows=$ROWS server_cpus=$SERVER_CPUS load_cpus=$LOAD_CPUS path=$URL_PATH rust_db_max_connections=${DB_CONNS:-default(1 for SQLite)}"
} > "$OUT/environment.txt"

start_target() { # name -> sets PID, URL
  local name="$1" db="$WORK/$1.sqlite3"
  cp "$WORK/master.sqlite3" "$db"
  case "$name" in
    caravel) URL="http://127.0.0.1:${PORT_BASE:-18000}$URL_PATH"
      DATABASE_URL="sqlite://$db?mode=rwc" taskset -c "$SERVER_CPUS" "$BLOG" runserver --addr 127.0.0.1:${PORT_BASE:-18000} >"$OUT/$name.log" 2>&1 & PID=$!;;
    axum) URL="http://127.0.0.1:$((${PORT_BASE:-18000}+1))$URL_PATH"
      DATABASE_URL="sqlite://$db?mode=rwc" ADDR=127.0.0.1:$((${PORT_BASE:-18000}+1)) taskset -c "$SERVER_CPUS" "$AXUM" >"$OUT/$name.log" 2>&1 & PID=$!;;
    django) URL="http://127.0.0.1:$((${PORT_BASE:-18000}+2))$URL_PATH"
      (cd bench/django && BENCH_DB_PATH="$db" exec taskset -c "$SERVER_CPUS" .venv/bin/gunicorn bench_site.wsgi \
        --bind 127.0.0.1:$((${PORT_BASE:-18000}+2)) --workers "$nproc_server" --log-level warning) >"$OUT/$name.log" 2>&1 & PID=$!;;
  esac
  for _ in $(seq 1 100); do curl -fs "$URL" -o /dev/null && return; sleep 0.2; done
  echo "$name failed to start; see $OUT/$name.log" >&2; exit 1
}

for name in caravel axum django; do
  echo "== $name"
  start_target "$name"
  # Response equality check: all targets must return the same body.
  curl -fs "$URL" | python3 -c "
import json,sys,hashlib
d=json.load(sys.stdin)
rows=d['results'] if isinstance(d,dict) else d
meta={k:v for k,v in d.items() if k!='results'} if isinstance(d,dict) else {}
print('rows',len(rows),'meta',json.dumps(meta,sort_keys=True),hashlib.sha256(json.dumps(d,sort_keys=True).encode()).hexdigest()[:16])" | tee "$OUT/$name.body-check.txt"
  taskset -c "$LOAD_CPUS" oha -z 5s -c "$CONNS" --no-tui "$URL" >/dev/null 2>&1 || true   # warm-up, discarded
  for rep in $(seq 1 "$REPS"); do
    python3 bench/sample.py "$PID" 0.5 "$OUT/$name.rep$rep.resources.json" & SAMPLER=$!
    taskset -c "$LOAD_CPUS" oha -z "${DURATION}s" -c "$CONNS" --no-tui --output-format json "$URL" > "$OUT/$name.rep$rep.oha.json" || true
    kill -TERM "$SAMPLER"; wait "$SAMPLER" 2>/dev/null || true
  done
  kill "$PID" 2>/dev/null || true; wait "$PID" 2>/dev/null || true
done

python3 bench/summarize.py "$OUT" | tee "$OUT/summary.md"
echo "raw results in $OUT"
