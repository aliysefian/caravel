"""Production-style settings for the benchmark comparison target.

Uses the same SQLite file as the Rust servers (unmanaged model on the existing
`blog_posts` table), DEBUG off, no admin, no sessions, no auth middleware.
"""
import os

SECRET_KEY = "benchmark-only-not-a-secret"
DEBUG = False
ALLOWED_HOSTS = ["127.0.0.1", "localhost"]
ROOT_URLCONF = "bench_site.urls"
INSTALLED_APPS = ["blog"]
MIDDLEWARE = []
DATABASES = {
    "default": {
        "ENGINE": "django.db.backends.sqlite3",
        "NAME": os.environ["BENCH_DB_PATH"],
        "CONN_MAX_AGE": None,  # persistent connections, like a pooled Rust server
    }
}
DEFAULT_AUTO_FIELD = "django.db.models.AutoField"
USE_TZ = True
WSGI_APPLICATION = "bench_site.wsgi.application"
