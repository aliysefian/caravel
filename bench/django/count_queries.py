"""SQL statements executed by one `GET /api/v1/posts` in the DRF target (reported by bench/query-counts.sh).

usage: BENCH_DB_PATH=<seeded sqlite file> python count_queries.py
"""
import os

os.environ.setdefault("DJANGO_SETTINGS_MODULE", "bench_site.settings")

import django

django.setup()

from django.db import connection
from django.test import Client
from django.test.utils import CaptureQueriesContext

client = Client()
with CaptureQueriesContext(connection) as ctx:
    r = client.get("/api/v1/posts?page_size=25", HTTP_HOST="127.0.0.1")
assert r.status_code == 200, r.status_code
print(f"QUERIES django-drf GET /api/v1/posts = {len(ctx.captured_queries)}")
