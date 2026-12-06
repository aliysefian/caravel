#!/usr/bin/env bash
# Starts a fresh blog server (new SQLite file, one admin) for the E2E run.
set -euo pipefail
BIN="${BLOG_BIN:-$(dirname "$0")/../target/release/blog}"
PORT="${E2E_PORT:-18900}"
WORK="$(mktemp -d)"
child=""
cleanup() { [ -n "$child" ] && kill "$child" 2>/dev/null; wait 2>/dev/null; rm -rf "$WORK"; }
trap cleanup EXIT TERM INT
# SQLite by default; E2E_DATABASE_URL points the run at an empty PostgreSQL database instead.
export DATABASE_URL="${E2E_DATABASE_URL:-sqlite://$WORK/e2e.sqlite3?mode=rwc}"
"$BIN" migrate
printf '%s\n' "${E2E_PASSWORD:-e2e correct horse battery}" | "$BIN" createsuperuser --username e2e-admin
# A restricted account that may only view posts.
printf '%s\n' "${E2E_PASSWORD:-e2e correct horse battery}" | "$BIN" createuser --username e2e-viewer
"$BIN" grant --username e2e-viewer --model posts --actions view
# Not `exec`: the shell must survive to run the cleanup trap.
"$BIN" runserver --addr "127.0.0.1:$PORT" &
child=$!
wait "$child"
