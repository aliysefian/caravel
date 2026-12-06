#!/usr/bin/env bash
# Create the benchmark database: schema via the real blog migration, then a
# deterministic dataset, so every target reads byte-identical data.
#
# usage: bench/seed.sh <blog-binary> <db-file> [rows=10000]
set -euo pipefail
BIN="$(realpath "${1:?blog binary}")"
DB="$(realpath -m "${2:?db file}")"
ROWS="${3:-10000}"
rm -f "$DB" "$DB-wal" "$DB-shm"
DATABASE_URL="sqlite://$DB?mode=rwc" "$BIN" migrate >/dev/null 2>&1
sqlite3 "$DB" <<SQL
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < $ROWS)
INSERT INTO blog_posts (title, content, published)
SELECT 'Post ' || i, printf('Body of post %d. ', i) || substr('lorem ipsum dolor sit amet ', 1, 27) || replace(hex(zeroblob(200)), '00', 'ab'), (i % 4 != 0)
FROM n;
SQL
echo "seeded $ROWS rows into $DB"
