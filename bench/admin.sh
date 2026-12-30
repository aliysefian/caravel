#!/usr/bin/env bash
# The Caravel admin against an equivalent Django admin, signed in as a superuser, on SQLite or PostgreSQL.
#
# Cases: `list`   the first page of posts (25 of ROWS, newest first, with the total)
#        `create` one new post: session, CSRF and validation, then the row and its audit entry in one transaction
#
# "Equivalent" means the same operation on the same table, not the same bytes: Caravel answers with JSON that its browser
# application renders, Django with a finished HTML page. The script checks that both list the same 25 records, and that every
# successful create really wrote one post and one audit row. See bench/README.md.
#
# usage: bench/admin.sh [--database sqlite|postgres] [--duration 10] [--connections 16] [--reps 3] [--rows 10000]
#                       [--server-cpus 0-3] [--load-cpus 4-5] [--db-connections N (default: Django's worker count)]
# PostgreSQL: BENCH_POSTGRES_URL=postgres://user:password@host:port/db  (a role that may create databases; two databases
# named caravel_bench_* are created and dropped).
set -euo pipefail
cd "$(dirname "$0")/.."

DATABASE=sqlite; DURATION=10; CONNS=16; REPS=3; ROWS=10000; SERVER_CPUS="0-3"; LOAD_CPUS="4-5"; DB_CONNS=""
while [ $# -gt 0 ]; do
  case "$1" in
    --database) DATABASE="$2"; shift 2;;
    --duration) DURATION="$2"; shift 2;;
    --connections) CONNS="$2"; shift 2;;
    --reps) REPS="$2"; shift 2;;
    --rows) ROWS="$2"; shift 2;;
    --server-cpus) SERVER_CPUS="$2"; shift 2;;
    --load-cpus) LOAD_CPUS="$2"; shift 2;;
    --db-connections) DB_CONNS="$2"; shift 2;;
    *) echo "unknown arg $1" >&2; exit 2;;
  esac
done
for tool in oha taskset sqlite3 python3 curl openssl; do command -v "$tool" >/dev/null || { echo "missing $tool" >&2; exit 1; }; done
WORKERS="$(taskset -c "$SERVER_CPUS" nproc)"
DB_CONNS="${DB_CONNS:-$WORKERS}"
BLOG="$(realpath "${BLOG_BIN:-target/release/blog}")"
[ -x "$BLOG" ] || { echo "build target/release/blog first (or set BLOG_BIN)" >&2; exit 1; }
PY="$PWD/bench/django/.venv/bin/python"
[ -x "$PY" ] || python3 -m venv bench/django/.venv
bench/django/.venv/bin/pip install -q -r bench/django/requirements.txt

OUT="$(realpath -m "bench/results/$(date -u +%Y%m%dT%H%M%SZ)-admin-$DATABASE")"
WORK="$(mktemp -d)"
declare -A PIDS=() URLS=()
sql() { # database-url statement -> rows, tab separated
  "$PY" - "$1" "$2" <<'PY'
import sys
url, statement = sys.argv[1:]
if url.startswith("sqlite"):
    import sqlite3
    db = sqlite3.connect(url.removeprefix("sqlite://").split("?")[0], timeout=20, isolation_level=None)
    rows = db.execute(statement).fetchall()
else:
    import psycopg
    with psycopg.connect(url, autocommit=True) as db:
        cursor = db.execute(statement)
        rows = cursor.fetchall() if cursor.description else []
for row in rows:
    print(*row, sep="\t")
PY
}
cleanup() {
  for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; done
  if [ "$DATABASE" = postgres ]; then
    for t in caravel django; do sql "$BENCH_POSTGRES_URL" "DROP DATABASE IF EXISTS caravel_bench_$t" || true; done
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT

if [ "$DATABASE" = postgres ]; then
  : "${BENCH_POSTGRES_URL:?set BENCH_POSTGRES_URL}"
  for t in caravel django; do
    sql "$BENCH_POSTGRES_URL" "DROP DATABASE IF EXISTS caravel_bench_$t"
    sql "$BENCH_POSTGRES_URL" "CREATE DATABASE caravel_bench_$t"
    URLS[$t]="${BENCH_POSTGRES_URL%/*}/caravel_bench_$t"
  done
  SERIES="generate_series(1, $ROWS) AS n(i)"; BODY="repeat('ab', 200)"
else
  for t in caravel django; do URLS[$t]="sqlite://$WORK/$t.sqlite3?mode=rwc"; done
  SERIES="(WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM s WHERE i < $ROWS) SELECT i FROM s) AS n"
  BODY="replace(hex(zeroblob(200)), '00', 'ab')"
fi
PASSWORD="$(openssl rand -hex 18)"
export DJANGO_SETTINGS_MODULE=bench_site.admin_settings
for t in caravel django; do
  # Both start from the blog's schema and the same rows.
  DATABASE_URL="${URLS[$t]}" "$BLOG" migrate >/dev/null 2>&1
  sql "${URLS[$t]}" "INSERT INTO blog_posts (title, content, published)
    SELECT 'Post ' || i, 'Body of post ' || i || '. ' || $BODY, (i % 4 <> 0) FROM $SERIES"
  [ "$DATABASE" = sqlite ] || sql "${URLS[$t]}" "VACUUM ANALYZE"
done
printf '%s\n' "$PASSWORD" | DATABASE_URL="${URLS[caravel]}" "$BLOG" createsuperuser --username benchmark-admin >/dev/null
(cd bench/django && export BENCH_DATABASE_URL="${URLS[django]}" && "$PY" manage.py migrate -v 0 \
  && DJANGO_SUPERUSER_PASSWORD="$PASSWORD" "$PY" manage.py createsuperuser --noinput --username benchmark-admin --email a@example.org >/dev/null)

mkdir -p "$OUT"
{
  echo "date_utc: $(date -u +%FT%TZ)"
  echo "git: $(git rev-parse HEAD) $(git status --porcelain | wc -l) dirty files"
  echo "kernel: $(uname -srm)"; echo "cpu: $(lscpu | grep -E 'Model name|^CPU\(s\)' | tr -s ' ' | tr '\n' ';')"
  echo "server_cpu_max_mhz: $(lscpu -e=CPU,MAXMHZ | tail -n +2 | taskset -c "$SERVER_CPUS" awk -v set="$SERVER_CPUS" 'BEGIN{n=split(set,p,",");for(i=1;i<=n;i++){split(p[i],r,"-");for(c=r[1];c<=(r[2]==""?r[1]:r[2]);c++)w[c]=1}} ($1 in w){printf "%s ",$2}')"
  echo "loadavg_before: $(cat /proc/loadavg)"
  echo "rustc: $(rustc --version)"; echo "python: $("$PY" --version)"
  echo "django: $("$PY" -c 'import django;print(django.__version__)') gunicorn sync workers: $WORKERS"
  if [ "$DATABASE" = postgres ]; then echo "database: $(sql "$BENCH_POSTGRES_URL" 'SELECT version()')"
  else echo "database: SQLite, WAL"; fi
  echo "params: duration=$DURATION connections=$CONNS reps=$REPS rows=$ROWS server_cpus=$SERVER_CPUS load_cpus=$LOAD_CPUS caravel_db_connections=$DB_CONNS"
} > "$OUT/environment.txt"

BASE="${PORT_BASE:-18200}"; C="http://127.0.0.1:$BASE"; D="http://127.0.0.1:$((BASE + 1))"
DATABASE_URL="${URLS[caravel]}" CARAVEL_DB_MAX_CONNECTIONS="$DB_CONNS" \
  taskset -c "$SERVER_CPUS" "$BLOG" runserver --addr "127.0.0.1:$BASE" >"$OUT/caravel.log" 2>&1 & PIDS[caravel]=$!
(cd bench/django && BENCH_DATABASE_URL="${URLS[django]}" exec taskset -c "$SERVER_CPUS" .venv/bin/gunicorn bench_site.wsgi \
  --bind "127.0.0.1:$((BASE + 1))" --workers "$WORKERS" --log-level warning) >"$OUT/django.log" 2>&1 & PIDS[django]=$!
for url in "$C/admin/" "$D/admin/login/"; do
  for _ in $(seq 1 100); do curl -fs "$url" -o /dev/null && continue 2; sleep 0.2; done
  echo "no answer from $url; see $OUT" >&2; exit 1
done

# Sign in: the session cookie and the CSRF token of each target.
curl -fsS -c "$WORK/c.jar" -H 'Content-Type: application/json' -o "$WORK/login.json" \
  -d "{\"username\":\"benchmark-admin\",\"password\":\"$PASSWORD\"}" "$C/admin/api/login"
C_CSRF="$("$PY" -c 'import json,sys; print(json.load(open(sys.argv[1]))["csrf_token"])' "$WORK/login.json")"
curl -fsS -c "$WORK/d.jar" -o /dev/null "$D/admin/login/"
jar() { awk -v name="$2" '$6 == name {print $7}' "$1"; }
curl -fsS -b "$WORK/d.jar" -c "$WORK/d.jar" -o /dev/null --data-urlencode "username=benchmark-admin" --data-urlencode "password=$PASSWORD" \
  -d "csrfmiddlewaretoken=$(jar "$WORK/d.jar" csrftoken)" "$D/admin/login/"
D_CSRF="$(jar "$WORK/d.jar" csrftoken)"
C_COOKIE="caravel_admin_session=$(jar "$WORK/c.jar" caravel_admin_session)"
D_COOKIE="sessionid=$(jar "$WORK/d.jar" sessionid); csrftoken=$D_CSRF"

request() { # target case -> ARGS, URL, EXPECT (the only status that counts as success)
  case "$1-$2" in
    caravel-list) ARGS=(-H "Cookie: $C_COOKIE"); URL="$C/admin/api/models/posts/records?per_page=25"; EXPECT=200;;
    django-list) ARGS=(-H "Cookie: $D_COOKIE"); URL="$D/admin/blog/post/"; EXPECT=200;;
    caravel-create) ARGS=(-m POST -H "Cookie: $C_COOKIE" -H "X-CSRF-Token: $C_CSRF" -H 'Content-Type: application/json'
      -d '{"title":"Benchmark write","content":"measured create","published":true}'); URL="$C/admin/api/models/posts/records"; EXPECT=201;;
    django-create) ARGS=(-m POST -H "Cookie: $D_COOKIE" -H 'Content-Type: application/x-www-form-urlencoded'
      -d "csrfmiddlewaretoken=$D_CSRF&title=Benchmark+write&content=measured+create&published=on"); URL="$D/admin/blog/post/add/"; EXPECT=302;;
  esac
}
request caravel list; curl -fsS "${ARGS[@]}" "$URL" > "$OUT/caravel.list.json"
request django list; curl -fsS "${ARGS[@]}" "$URL" > "$OUT/django.list.html"
"$PY" - "$OUT" "$ROWS" <<'PY'
import json, re, sys
out, rows = sys.argv[1], int(sys.argv[2])
caravel = json.load(open(f"{out}/caravel.list.json"))
html = open(f"{out}/django.list.html").read()
ids = [r["id"] for r in caravel["results"]]
shown = [int(i) for i in dict.fromkeys(re.findall(r"/admin/blog/post/(\d+)/change/", html))]
assert ids == shown and len(ids) == 25, (ids, shown)
assert caravel["total"] == rows and f"{rows} posts" in html, "totals differ"
print(f"both list the same 25 records and the total {rows}")
PY

counts() { # posts and audit rows
  local audit="SELECT count(*) FROM admin_audit_log WHERE event = 'create'"
  [ "$1" = caravel ] || audit="SELECT count(*) FROM django_admin_log WHERE action_flag = 1"
  echo "$(sql "${URLS[$1]}" "SELECT count(*) FROM blog_posts") $(sql "${URLS[$1]}" "$audit")"
}
load() { taskset -c "$LOAD_CPUS" oha --redirect 0 -c "$CONNS" --no-tui --output-format json "$@"; }
declare -A BEFORE=()
for case in list create; do
  mkdir -p "$OUT/$case"
  echo "{\"caravel\": \"$([ "$case" = list ] && echo 200 || echo 201)\", \"django\": \"$([ "$case" = list ] && echo 200 || echo 302)\"}" > "$OUT/$case/expected.json"
  for t in caravel django; do
    BEFORE[$t]="$(counts "$t")"
    request "$t" "$case"; load -z 2s "${ARGS[@]}" "$URL" > "$OUT/$case/$t.warmup.json"
  done
  for rep in $(seq 1 "$REPS"); do
    for t in caravel django; do   # alternating, so that a drift of the machine meets both
      request "$t" "$case"
      python3 bench/sample.py "${PIDS[$t]}" 0.5 "$OUT/$case/$t.rep$rep.resources.json" & sampler=$!
      load -z "${DURATION}s" "${ARGS[@]}" "$URL" > "$OUT/$case/$t.rep$rep.oha.json"
      kill -TERM "$sampler"; wait "$sampler" 2>/dev/null || true
    done
  done
  if [ "$case" = create ]; then
    sleep 1   # requests cut off at the deadline may still commit
    for t in caravel django; do
      "$PY" - "$OUT/$case" "$t" ${BEFORE[$t]} $(counts "$t") <<'PY'
import glob, json, sys
out, target, *numbers = sys.argv[1:]
posts0, audit0, posts1, audit1 = map(int, numbers)
want = json.load(open(f"{out}/expected.json"))[target]
answered = cut = 0
for f in glob.glob(f"{out}/{target}.warmup.json") + glob.glob(f"{out}/{target}.rep*.oha.json"):
    d = json.load(open(f))
    answered += d["statusCodeDistribution"].get(want, 0)
    cut += sum(d["errorDistribution"].values())
posts, audit = posts1 - posts0, audit1 - audit0
assert posts == audit, (target, "posts", posts, "audit rows", audit)
assert answered <= posts <= answered + cut, (target, "answered", answered, "written", posts, "cut off", cut)
print(f"{target}: {answered} successful answers, {posts} posts and {audit} audit rows written")
PY
    done | tee "$OUT/$case/writes-check.txt"
  fi
done
echo "loadavg_after: $(cat /proc/loadavg)" >> "$OUT/environment.txt"
for case in list create; do echo; echo "### $case"; echo; python3 bench/summarize.py "$OUT/$case"; done | tee "$OUT/summary.md"
echo "raw results in $OUT"
