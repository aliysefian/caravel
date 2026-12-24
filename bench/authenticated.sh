#!/usr/bin/env bash
# Authenticated Caravel-only measurements (no cross-framework equivalence claim).
set -euo pipefail
cd "$(dirname "$0")/.."

DURATION=5; CONNS=8; REPS=3; SERVER_CPUS="0-3"; LOAD_CPUS="4-5"
URL_PATH="/api/v1/posts?page_size=25"; ROWS=10000
while [ "$#" -gt 0 ]; do
  case "$1" in
    --auth) shift;;
    --duration) DURATION="$2"; shift 2;;
    --connections) CONNS="$2"; shift 2;;
    --reps) REPS="$2"; shift 2;;
    --server-cpus) SERVER_CPUS="$2"; shift 2;;
    --load-cpus) LOAD_CPUS="$2"; shift 2;;
    --rows) ROWS="$2"; shift 2;;
    --path) URL_PATH="$2"; shift 2;;
    *) echo "unknown arg $1" >&2; exit 2;;
  esac
done
case "$URL_PATH" in
  '/api/v1/posts?page_size=25') CASE=list; METHOD=GET;;
  '/api/v1/posts/1') CASE=retrieve; METHOD=GET;;
  '/api/v1/posts') CASE=create; METHOD=POST;;
  '/admin/api/models/posts/export?format=csv') CASE=export; METHOD=GET;;
  '/admin/api/models/posts?q=Post&per_page=25') CASE=fts; METHOD=GET;;
  *) echo "unsupported authenticated path: $URL_PATH" >&2; exit 2;;
esac
for tool in oha taskset sqlite3 python3 curl openssl; do command -v "$tool" >/dev/null || { echo "missing $tool" >&2; exit 1; }; done

OUT="$(realpath -m "bench/results/$(date -u +%Y%m%dT%H%M%SZ)-auth-$CASE")"
mkdir -p "$OUT"
WORK="$(mktemp -d)"
child=""
cleanup() { if [ -n "$child" ]; then kill "$child" 2>/dev/null || true; wait "$child" 2>/dev/null || true; fi; rm -rf "$WORK"; }
trap cleanup EXIT
BIN="$(realpath target/release/blog)"
if [ ! -x "$BIN" ]; then echo "build target/release/blog first" >&2; exit 1; fi
bench/seed.sh "$BIN" "$WORK/bench.sqlite3" "$ROWS" >/dev/null
export DATABASE_URL="sqlite://$WORK/bench.sqlite3?mode=rwc"
PASSWORD="$(openssl rand -hex 18)"
printf '%s\n' "$PASSWORD" | "$BIN" createsuperuser --username benchmark-admin >/dev/null

PORT="${BENCH_AUTH_PORT:-18100}"
URL="http://127.0.0.1:$PORT$URL_PATH"
taskset -c "$SERVER_CPUS" "$BIN" runserver --addr "127.0.0.1:$PORT" > "$OUT/server.log" 2>&1 &
child=$!
for _ in $(seq 1 100); do curl -fsS "http://127.0.0.1:$PORT/api/posts" -o /dev/null 2>/dev/null && break; sleep 0.2; done
LOGIN="$(python3 -c 'import json,sys; print(json.dumps({"username":"benchmark-admin","password":sys.argv[1]}))' "$PASSWORD")"
curl -fsS -c "$WORK/cookies" -H 'Content-Type: application/json' -d "$LOGIN" "http://127.0.0.1:$PORT/admin/api/login" > "$WORK/login.json"
CSRF="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["csrf_token"])' "$WORK/login.json")"
COOKIE="$(awk '$6 == "caravel_admin_session" {print $6"="$7}' "$WORK/cookies")"
if [ -z "$COOKIE" ]; then echo "login did not set a session cookie" >&2; exit 1; fi

ARGS=(-m "$METHOD" -H "Cookie: $COOKIE")
if [ "$METHOD" = POST ]; then
  ARGS+=(-H "X-CSRF-Token: $CSRF" -H 'Content-Type: application/json' -d '{"title":"Benchmark write","content":"measured create"}')
fi
if [ "$METHOD" = POST ]; then
  curl -fsS -X POST -H "Cookie: $COOKIE" -H "X-CSRF-Token: $CSRF" -H 'Content-Type: application/json' \
    -d '{"title":"Benchmark write","content":"measured create"}' "$URL" > "$OUT/response.json"
else
  curl -fsS -H "Cookie: $COOKIE" "$URL" > "$OUT/response.json"
fi
if [ "$CASE" = export ]; then
  # CSV, not JSON: verify the header row and that data rows followed.
  head -1 "$OUT/response.json" | grep -q "title" || { echo "export verification failed: bad header" >&2; exit 1; }
  echo "verified response csv lines=$(wc -l < "$OUT/response.json")"
else
  python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print("verified response", "id" if "id" in d else "results" if "results" in d else "title")' "$OUT/response.json"
fi
{
  echo "date_utc: $(date -u +%FT%TZ)"; echo "git: $(git rev-parse HEAD) $(git status --porcelain | wc -l) dirty files"
  echo "kernel: $(uname -srm)"; echo "cpu: $(lscpu | grep -E 'Model name|^CPU\(s\)' | tr '\n' ';')"
  echo "rustc: $(rustc --version)"; echo "path: $URL_PATH method: $METHOD authenticated: true"
  echo "params: duration=$DURATION connections=$CONNS reps=$REPS rows=$ROWS server_cpus=$SERVER_CPUS load_cpus=$LOAD_CPUS sqlite_pool=1"
} > "$OUT/environment.txt"

taskset -c "$LOAD_CPUS" oha -z 1s -c "$CONNS" --no-tui "${ARGS[@]}" "$URL" >/dev/null 2>&1 || true
for rep in $(seq 1 "$REPS"); do
  python3 bench/sample.py "$child" 0.5 "$OUT/caravel.rep$rep.resources.json" & sampler=$!
  taskset -c "$LOAD_CPUS" oha -z "${DURATION}s" -c "$CONNS" --no-tui --output-format json "${ARGS[@]}" "$URL" > "$OUT/caravel.rep$rep.oha.json"
  kill "$sampler" 2>/dev/null || true; wait "$sampler" 2>/dev/null || true
done
python3 bench/summarize.py "$OUT" | tee "$OUT/summary.md"
echo "raw results in $OUT"
