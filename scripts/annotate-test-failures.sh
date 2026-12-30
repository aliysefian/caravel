#!/usr/bin/env bash
# Repeats the failures in a `cargo test` log as GitHub annotations, which are readable without opening (and being
# signed in for) the full log.
#
# usage: scripts/annotate-test-failures.sh test.log
set -euo pipefail
LOG="${1:?usage: annotate-test-failures.sh <log>}"

annotate() { # title; message on stdin
  local text
  text="$(head -c 3500)"
  [ -n "$text" ] || return 0
  text="${text//'%'/%25}"
  text="${text//$'\r'/}"
  text="${text//$'\n'/%0A}"
  printf '::error title=%s::%s\n' "$1" "$text"
}

# The names cargo lists at the end of each failing test binary, and binaries that died without a list.
{ sed -n '/^failures:$/,/^test result/p' "$LOG" | grep -E '^(    |test result)' | sort -u || true
  grep -E '^error: |process didn.t exit successfully|SIG[A-Z]+' "$LOG" || true; } | annotate 'Failed tests'
# Without the panics that say a passing test expects them; others that a passing test catches are still included.
awk '/panicked at/ { head = $0; left = 3; next }
     head != ""    { if (/^expected by this test/) left = 0; else print head; head = "" }
     left > 0      { print; left-- }
     END           { if (head != "") print head }' "$LOG" | annotate 'Panics'
