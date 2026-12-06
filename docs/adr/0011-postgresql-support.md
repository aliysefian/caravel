# ADR-0011: PostgreSQL support

**Status:** Accepted

## Decision
SeaORM already abstracts the database, so support is a matter of enabling `sqlx-postgres`, removing SQLite-isms, and
**proving** it by running the whole test suite on both backends. The backend is chosen at run time from the URL scheme
(`sqlite://…` or `postgres://…`); both drivers are always compiled in.

SQLite-isms removed or isolated:

| Was | Now |
|---|---|
| `PRAGMA journal_mode = WAL` on every connect | only for SQLite file databases |
| search with `LIKE` (case-insensitive only on SQLite) | `LOWER(col) LIKE lower(pattern) ESCAPE '\'` on both |
| `UPDATE admin_users SET is_superuser = 1` in a migration | `= TRUE` (valid on both) |
| `check_schema` via `PRAGMA table_info` | SQLite keeps the pragma; PostgreSQL reads `information_schema` (types, `varchar(n)`, nullability, primary key) |
| a `ON DELETE RESTRICT` violation reported as a generic error | recognised by message too: SQLite reports it as extended code 1811, which SeaORM does not classify |

`caravel_orm::testing::TestDatabase` gives each test a throwaway database: a SQLite file, or, when
`CARAVEL_TEST_DATABASE_URL` is set, a freshly created, uniquely named PostgreSQL database that is dropped
(`DROP DATABASE … WITH (FORCE)`) afterwards. Application authors can use it in their own suites.

## Evidence
On PostgreSQL 17: the ORM suite (including the 8-writer ETag race, with real concurrent connections), all blog integration
tests (auth, CSRF, concurrency, permissions, audit, up/down/partial migrations, `check_schema`), the background-job tests,
the release-binary smoke test, and all Playwright tests. CI runs the Rust suite on both backends.

## Differences you should know
* A failed `INSERT` still consumes a PostgreSQL sequence value, so ids can have gaps SQLite does not produce.
* `LOWER()` is locale-aware on PostgreSQL but ASCII-only on SQLite, so non-ASCII case-insensitive search differs.
* Only PostgreSQL **17** has been tested. MySQL/MariaDB are not supported (no driver feature enabled, nothing tested).
* Connection pooling uses sqlx's defaults; nothing is tuned.
