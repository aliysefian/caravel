#!/usr/bin/env bash
# Smoke test of a built project binary: migrate, create admin, serve, and drive
# the embedded UI + API with curl. Runs with a minimal PATH so Node.js (or
# anything else) cannot be silently relied on.
#
# usage: scripts/smoke.sh path/to/blog-binary [port]
set -euo pipefail

BIN="$(realpath "${1:?usage: smoke.sh <binary> [port]}")"
PORT="${2:-18765}"
WORK="$(mktemp -d)"
trap 'kill "${SERVER_PID:-0}" 2>/dev/null || true; wait 2>/dev/null || true; rm -rf "$WORK"' EXIT

# SQLite in a temp dir by default; set SMOKE_DATABASE_URL to an *empty* PostgreSQL database to smoke-test that backend.
DB_URL="${SMOKE_DATABASE_URL:-sqlite://$WORK/smoke.sqlite3?mode=rwc}"
run() { env -i PATH=/usr/bin:/bin HOME="$WORK" DATABASE_URL="$DB_URL" "$BIN" "$@"; }
fail() { echo "SMOKE FAIL: $*" >&2; exit 1; }
BASE="http://127.0.0.1:$PORT"

command -v node >/dev/null 2>&1 && echo "note: node exists on this machine but is not on the binary's PATH"

run migrate
printf 'a long smoke-test password\n' | run createsuperuser --username smoke

# Refuses public exposure without the TLS-proxy assertion.
if run runserver --addr 0.0.0.0:$PORT 2>"$WORK/refuse.log"; then fail "binds publicly without --behind-tls-proxy"; fi
grep -q "non-loopback" "$WORK/refuse.log" || fail "missing non-loopback refusal message"

# A stale server on this port would answer instead of ours and could mask failures.
if curl -s -o /dev/null "$BASE/admin/"; then fail "port $PORT is already in use"; fi

# Started directly (env execs the binary) so $! is the server's own PID.
env -i PATH=/usr/bin:/bin HOME="$WORK" DATABASE_URL="$DB_URL" \
  "$BIN" runserver --addr 127.0.0.1:$PORT >"$WORK/server.log" 2>&1 &
SERVER_PID=$!
for _ in $(seq 1 50); do curl -fs "$BASE/admin/" -o /dev/null && break; sleep 0.2; done
kill -0 "$SERVER_PID" 2>/dev/null || fail "server exited during startup: $(tail -3 "$WORK/server.log")"

# Embedded UI
html="$(curl -fs "$BASE/admin/")"
echo "$html" | grep -q '<div id="root">' || fail "index.html not served"
asset="$(echo "$html" | grep -o '/admin/assets/[^"]*\.js' | head -1)"
[ -n "$asset" ] || fail "no JS bundle referenced"
ctype="$(curl -fsI "$BASE$asset" | tr -d '\r' | grep -i '^content-type:')"
echo "$ctype" | grep -qi javascript || fail "bad JS content type: $ctype"
curl -fs -o /dev/null "$BASE$asset"

# API: unauthenticated is refused
[ "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/admin/api/models")" = 401 ] || fail "anonymous API access"

# Login, create, list, delete
JAR="$WORK/jar"
login="$(curl -fs -c "$JAR" -H 'Content-Type: application/json' \
  -d '{"username":"smoke","password":"a long smoke-test password"}' "$BASE/admin/api/login")"
csrf="$(echo "$login" | sed -E 's/.*"csrf_token":"([0-9a-f]+)".*/\1/')"
[ ${#csrf} = 64 ] || fail "no csrf token in $login"
post() { curl -s -b "$JAR" -H "X-CSRF-Token: $csrf" -H 'Content-Type: application/json' "$@"; }
created="$(post -d '{"title":"smoke","content":"it works","published":true}' "$BASE/admin/api/models/posts/records")"
echo "$created" | grep -q '"title":"smoke"' || fail "create failed: $created"
bad="$(post -o /dev/null -w '%{http_code}' -d '{"title":"","content":"x","published":true}' "$BASE/admin/api/models/posts/records")"
[ "$bad" = 422 ] || fail "invalid input not rejected: $bad"
nocsrf="$(curl -s -o /dev/null -w '%{http_code}' -b "$JAR" -H 'Content-Type: application/json' -d '{}' "$BASE/admin/api/models/posts/records")"
[ "$nocsrf" = 403 ] || fail "CSRF not enforced: $nocsrf"
curl -fs "$BASE/api/posts" | grep -q '"title":"smoke"' || fail "public endpoint"
# Updates/deletes need If-Match: refused without it, refused when stale, accepted when current.
item="$BASE/admin/api/models/posts/records/1"
etag_of() { curl -fsI -b "$JAR" "$item" | tr -d '\r' | awk 'tolower($1)=="etag:"{print $2}'; }
[ "$(post -o /dev/null -w '%{http_code}' -X DELETE "$item")" = 428 ] || fail "delete without If-Match not refused"
etag="$(etag_of)"
[ -n "$etag" ] || fail "no ETag on GET"
[ "$(post -o /dev/null -w '%{http_code}' -X PATCH -H "If-Match: $etag" -d '{"title":"changed"}' "$item")" = 200 ] || fail "patch with current ETag"
[ "$(post -o /dev/null -w '%{http_code}' -X DELETE -H "If-Match: $etag" "$item")" = 412 ] || fail "stale ETag accepted"
etag="$(etag_of)"
[ "$(post -o /dev/null -w '%{http_code}' -X DELETE -H "If-Match: $etag" "$item")" = 204 ] || fail "delete"

# Audit log: a superuser sees the activity; a restricted account is denied.
curl -fs -b "$JAR" "$BASE/admin/api/audit" | grep -q '"event":"delete"' || fail "audit log missing delete"
printf 'another long password 1\n' | run createuser --username limited >/dev/null 2>&1
run grant --username limited --model posts --actions view >/dev/null 2>&1
LJAR="$WORK/ljar"
lcsrf="$(curl -fs -c "$LJAR" -H 'Content-Type: application/json' -d '{"username":"limited","password":"another long password 1"}' "$BASE/admin/api/login" | sed -E 's/.*"csrf_token":"([0-9a-f]+)".*/\1/')"
[ "$(curl -s -o /dev/null -w '%{http_code}' -b "$LJAR" "$BASE/admin/api/models/posts/records")" = 200 ] || fail "viewer cannot view"
[ "$(curl -s -o /dev/null -w '%{http_code}' -b "$LJAR" -H "X-CSRF-Token: $lcsrf" -H 'Content-Type: application/json' -d '{"title":"x","content":"y","published":true}' "$BASE/admin/api/models/posts/records")" = 403 ] || fail "viewer could create"
[ "$(curl -s -o /dev/null -w '%{http_code}' -b "$LJAR" "$BASE/admin/api/audit")" = 403 ] || fail "viewer could read audit log"

# Background worker lifecycle (only when a Redis is available): start, run, SIGTERM -> clean exit 0.
if [ -n "${SMOKE_REDIS_URL:-}" ]; then
  env -i PATH=/usr/bin:/bin HOME="$WORK" DATABASE_URL="$DB_URL" REDIS_URL="$SMOKE_REDIS_URL" \
    "$BIN" worker --queue-namespace "smoke-$$" --audit-retention-days 365 >"$WORK/worker.log" 2>&1 &
  WORKER_PID=$!
  for _ in $(seq 1 50); do grep -q "worker started" "$WORK/worker.log" 2>/dev/null && break; sleep 0.2; done
  grep -q "worker started" "$WORK/worker.log" || fail "worker did not start: $(tail -3 "$WORK/worker.log")"
  sleep 1.5
  kill -0 "$WORKER_PID" 2>/dev/null || fail "worker exited early: $(tail -3 "$WORK/worker.log")"
  kill -TERM "$WORKER_PID"
  for _ in $(seq 1 100); do kill -0 "$WORKER_PID" 2>/dev/null || break; sleep 0.1; done
  if kill -0 "$WORKER_PID" 2>/dev/null; then kill -9 "$WORKER_PID"; fail "worker ignored SIGTERM"; fi
  wait "$WORKER_PID" && wstatus=0 || wstatus=$?
  [ "$wstatus" = 0 ] || fail "worker exit status $wstatus"
  grep -q "worker stopped" "$WORK/worker.log" || fail "worker did not log a clean stop"
  echo "worker lifecycle OK"
fi

echo "SMOKE OK"
