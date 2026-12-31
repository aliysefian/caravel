#!/usr/bin/env bash
# Starts a fresh blog server (new SQLite file, one admin) for the E2E run.
set -euo pipefail
BIN="${BLOG_BIN:-$(dirname "$0")/../target/release/blog}"
PORT="${E2E_PORT:-18900}"
WORK="$(mktemp -d)"
child=""
worker=""
cleanup() {
  [ -n "$worker" ] && kill "$worker" 2>/dev/null
  [ -n "$child" ] && kill "$child" 2>/dev/null
  wait 2>/dev/null
  rm -rf "$WORK"
}
trap cleanup EXIT TERM INT
# SQLite by default; E2E_DATABASE_URL points the run at an empty PostgreSQL database instead.
export DATABASE_URL="${E2E_DATABASE_URL:-sqlite://$WORK/e2e.sqlite3?mode=rwc}"
export BLOG_MEDIA_DIR="$WORK/media"
# Password reset mails go to the test's own mail server (`x-accounts.spec.ts`), which listens one port higher.
export BLOG_PUBLIC_URL="http://127.0.0.1:$PORT"
export BLOG_SMTP__HOST=127.0.0.1 BLOG_SMTP__PORT="$((PORT + 1))" BLOG_SMTP__SECURITY=plaintext
export BLOG_SMTP__FROM=noreply@example.com
"$BIN" migrate
printf '%s\n' "${E2E_PASSWORD:-e2e correct horse battery}" | "$BIN" createsuperuser --username e2e-admin
# A restricted account that may only view posts. Staff (so it can reach /admin/ at all,
# ADR-0021); its grants still limit what it may do there.
printf '%s\n' "${E2E_PASSWORD:-e2e correct horse battery}" | "$BIN" createuser --username e2e-viewer --staff
# Not staff: it signs in on the public pages only.
printf '%s\n' "${E2E_PASSWORD:-e2e correct horse battery}" | "$BIN" createuser --username e2e-reader --email reader@example.com
"$BIN" grant --username e2e-viewer --model posts --actions view
# E2E_REDIS_URL turns on the jobs dashboard: the server reads the queues of a real worker run beside it.
redis_args=()
if [ -n "${E2E_REDIS_URL:-}" ]; then
  ns="e2e-$$"
  redis_args=(--redis-url "$E2E_REDIS_URL" --queue-namespace "$ns")
  "$BIN" worker --redis-url "$E2E_REDIS_URL" --queue-namespace "$ns" &
  worker=$!
fi
# Not `exec`: the shell must survive to run the cleanup trap.
"$BIN" runserver --addr "127.0.0.1:$PORT" "${redis_args[@]}" &
child=$!
wait "$child"
