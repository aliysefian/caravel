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

# Template reloading is for debug builds: a release binary refuses the setting instead of ignoring it.
if env -i PATH=/usr/bin:/bin HOME="$WORK" DATABASE_URL="$DB_URL" BLOG_RELOAD_TEMPLATES=true \
  "$BIN" runserver --addr 127.0.0.1:$PORT 2>"$WORK/reload.log"; then fail "release build accepts BLOG_RELOAD_TEMPLATES"; fi
grep -q "only available in debug builds" "$WORK/reload.log" || fail "missing reload refusal: $(cat "$WORK/reload.log")"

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
# The public pages: index, post, comment form (embedded templates, strict CSP).
curl -fs "$BASE/" | grep -q '<a href="/posts/1">smoke</a>' || fail "public index"
curl -fs "$BASE/posts/1" | grep -q 'it works' || fail "post page"
curl -fsI "$BASE/posts/1" | grep -qi "^content-security-policy: default-src 'self'; img-src" || fail "page CSP"
# Static files are embedded and named by their content; the smoke test runs without the source tree's help.
css="$(curl -fs "$BASE/" | grep -Eo '/static/blog\.[0-9a-f]{12}\.css')" || fail "no hashed stylesheet in the page"
cssh="$(curl -fsI "$BASE$css" | tr -d '\r')"
echo "$cssh" | grep -qi '^content-type: text/css' || fail "stylesheet type"
echo "$cssh" | grep -qi '^cache-control: public, max-age=31536000, immutable' || fail "stylesheet caching"
echo "$cssh" | grep -qi "^content-security-policy: default-src 'self'; img-src" || fail "stylesheet CSP"
cssetag="$(echo "$cssh" | awk 'tolower($1)=="etag:"{print $2}')"
[ "$(curl -s -o /dev/null -w '%{http_code}' -H "If-None-Match: $cssetag" "$BASE$css")" = 304 ] || fail "stylesheet revalidation"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/static/blog.0123456789ab.css")" = 404 ] || fail "stale stylesheet"
comment() { curl -s -o /dev/null -w '%{http_code}' "$@" "$BASE/posts/1/comments"; }
[ "$(comment -d 'author=smoke&body=first')" = 303 ] || fail "anonymous comment"
[ "$(comment -H 'Origin: http://evil.test' -d 'author=smoke&body=x')" = 403 ] || fail "cross-site comment not refused"
[ "$(comment -b "$JAR" -d 'body=x')" = 403 ] || fail "comment CSRF not enforced"
[ "$(comment -b "$JAR" -d "csrf_token=$csrf&body=second")" = 303 ] || fail "signed-in comment"
[ "$(comment -d 'author=&body=x')" = 422 ] || fail "invalid comment not rejected"
curl -fs "$BASE/posts/1" | grep -q '>second<' || fail "comment not shown"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/posts/999999")" = 404 ] || fail "missing post"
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
# createuser makes a non-staff account: it can sign in, but every /admin/ route is a 403 (ADR-0021).
printf 'another long password 1\n' | run createuser --username limited >/dev/null 2>&1
LJAR="$WORK/ljar"
curl -fs -c "$LJAR" -H 'Content-Type: application/json' -d '{"username":"limited","password":"another long password 1"}' "$BASE/admin/api/login" >/dev/null || fail "non-staff account cannot sign in"
for p in models/posts/records audit; do
  [ "$(curl -s -o /dev/null -w '%{http_code}' -b "$LJAR" "$BASE/admin/api/$p")" = 403 ] || fail "non-staff account reached /admin/api/$p"
done
# createuser --staff opens /admin/ again; the grants still decide what it may do there.
printf 'a third long password\n' | run createuser --username staffer --staff >/dev/null 2>&1
run grant --username staffer --model posts --actions view >/dev/null 2>&1
SJAR="$WORK/sjar"
scsrf="$(curl -fs -c "$SJAR" -H 'Content-Type: application/json' -d '{"username":"staffer","password":"a third long password"}' "$BASE/admin/api/login" | sed -E 's/.*"csrf_token":"([0-9a-f]+)".*/\1/')"
[ "$(curl -s -o /dev/null -w '%{http_code}' -b "$SJAR" "$BASE/admin/api/models/posts/records")" = 200 ] || fail "staff account cannot view"
[ "$(curl -s -o /dev/null -w '%{http_code}' -b "$SJAR" -H "X-CSRF-Token: $scsrf" -H 'Content-Type: application/json' -d '{"title":"x","content":"y","published":true}' "$BASE/admin/api/models/posts/records")" = 403 ] || fail "staff account could create"
[ "$(curl -s -o /dev/null -w '%{http_code}' -b "$SJAR" "$BASE/admin/api/audit")" = 403 ] || fail "staff account could read audit log"

# ---- REST API (/api/v1), its OpenAPI document and the embedded Swagger UI --------------------------------
REST="$BASE/api/v1/posts"
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
[ "$(code "$REST")" = 200 ] || fail "anonymous read of the public REST list"
[ "$(code -X POST -H 'Content-Type: application/json' -d '{"title":"x","content":"y"}' "$REST")" = 401 ] || fail "anonymous REST write not refused"
# Errors are Problem Details.
ptype="$(curl -s -o /dev/null -w '%{content_type}' "$REST/999999")"
echo "$ptype" | grep -q 'application/problem+json' || fail "404 is not a problem document: $ptype"
rcreated="$(post -d '{"title":"rest smoke","content":"via REST"}' "$REST")"
echo "$rcreated" | grep -q '"title":"rest smoke"' || fail "REST create failed: $rcreated"
rid="$(echo "$rcreated" | sed -E 's/.*"id":([0-9]+).*/\1/')"
ritem="$REST/$rid"
[ "$(code -b "$JAR" -H 'Content-Type: application/json' -d '{"title":"x","content":"y"}' "$REST")" = 403 ] || fail "REST CSRF not enforced"
[ "$(post -o /dev/null -w '%{http_code}' -d '{"title":"x","content":"y","published":true}' "$REST")" = 422 ] || fail "mass assignment of published not refused"
[ "$(post -o /dev/null -w '%{http_code}' -X PATCH -d '{"title":"z"}' "$ritem")" = 428 ] || fail "REST PATCH without If-Match not refused"
retag="$(curl -fsI -b "$JAR" "$ritem" | tr -d '\r' | awk 'tolower($1)=="etag:"{print $2}')"
[ -n "$retag" ] || fail "no ETag on REST GET"
[ "$(post -o /dev/null -w '%{http_code}' -X PATCH -H "If-Match: $retag" -d '{"title":"rest smoke 2"}' "$ritem")" = 200 ] || fail "REST PATCH with current ETag"
[ "$(post -o /dev/null -w '%{http_code}' -X PATCH -H "If-Match: $retag" -d '{"title":"stale"}' "$ritem")" = 412 ] || fail "REST stale ETag accepted"
# The admin API sees the same record (one database, one set of models).
curl -fs -b "$JAR" "$BASE/admin/api/models/posts/records/$rid" | grep -q '"title":"rest smoke 2"' || fail "admin does not see the REST change"
retag="$(curl -fsI -b "$JAR" "$ritem" | tr -d '\r' | awk 'tolower($1)=="etag:"{print $2}')"
pub="$(post -H "If-Match: $retag" -X POST "$ritem/publish")"
echo "$pub" | grep -q '"published":true' || fail "publish action: $pub"
retag="$(curl -fsI -b "$JAR" "$ritem" | tr -d '\r' | awk 'tolower($1)=="etag:"{print $2}')"
[ "$(post -o /dev/null -w '%{http_code}' -H "If-Match: $retag" -X POST "$ritem/publish")" = 409 ] || fail "second publish not a conflict"
curl -fs "$REST?search=rest" | grep -q '"count":1' || fail "published post not visible anonymously"
[ "$(code "$REST?ordering=content")" = 400 ] || fail "ordering by a non-allowlisted field accepted"
[ "$(code "$REST?page_size=1000")" = 400 ] || fail "page size cap not enforced"

# OpenAPI document: closed to anonymous callers, generated from the live routes.
[ "$(code "$BASE/openapi.json")" = 401 ] || fail "OpenAPI document is public"
curl -fs -b "$JAR" "$BASE/openapi.json" -o "$WORK/openapi.json"
grep -q '"openapi":"3.1' "$WORK/openapi.json" || fail "not an OpenAPI 3.1 document"
for p in '"/api/v1/posts"' '"/api/v1/posts/{id}"' '"/api/v1/posts/{id}/publish"' '"/api/v1/blog/summary"'; do
  grep -q "$p" "$WORK/openapi.json" || fail "document lacks $p"
done
# `openapi export` needs no database and produces the same document.
run openapi export --output "$WORK/exported.json" 2>/dev/null
if command -v python3 >/dev/null 2>&1; then
  python3 - "$WORK/openapi.json" "$WORK/exported.json" <<'PY' || fail "exported document differs from the served one"
import json, sys
a, b = (json.load(open(p)) for p in sys.argv[1:3])
assert a == b, "documents differ"
ids = [op["operationId"] for item in a["paths"].values() for m, op in item.items() if m in ("get","put","post","patch","delete")]
assert len(ids) == len(set(ids)) >= 7, ids
PY
else
  echo "note: python3 not found; skipped the exported-vs-served document comparison"
fi

# Swagger UI is embedded: served by the binary, no external references, assets with the right content types.
docs="$(curl -fs "$BASE/docs/")"
echo "$docs" | grep -q 'swagger-ui' || fail "Swagger UI page not served"
echo "$docs" | grep -Eq 'https?://' && fail "Swagger UI page references an external URL"
for a in $(echo "$docs" | grep -Eo '"[^"]+\.(js|css)"' | tr -d '"' | sed 's#^\./##'); do
  ct="$(curl -fsI "$BASE/docs/$a" | tr -d '\r' | grep -i '^content-type:')" || fail "Swagger asset $a not served"
  case "$a" in *.js) echo "$ct" | grep -qi javascript || fail "bad content type for $a: $ct";; *.css) echo "$ct" | grep -qi text/css || fail "bad content type for $a: $ct";; esac
done
csp="$(curl -fsI "$BASE/docs/" | tr -d '\r' | grep -i '^content-security-policy:')"
echo "$csp" | grep -q "style-src 'self' 'unsafe-inline'" || fail "docs CSP: $csp"
apicsp="$(curl -fsI -b "$JAR" "$REST" | tr -d '\r' | grep -i '^content-security-policy:')"
echo "$apicsp" | grep -q "unsafe-inline" && fail "inline styles allowed outside the docs: $apicsp"
echo "REST + OpenAPI + Swagger UI OK"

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
