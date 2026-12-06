# Example: the blog

`examples/blog` is the vertical slice.

| File | Role |
|---|---|
| `src/post.rs` | `Post` model: `id` (auto-increment), `title` (≤ 200), `content` (text), `published` (bool) |
| `src/migrator/m20260101_000001_create_post.rs` | explicit migration creating `blog_posts` |
| `src/migrator.rs` | admin migrations first, then the app's |
| `src/lib.rs` | `admin_site()` registers `Post`; `router()` adds `/` → `/admin/` and a public read endpoint |
| `src/main.rs` | `caravel_cli::run::<Blog>()` |

`blog/tests/migrations.rs::model_metadata_matches_the_migrated_schema` runs `check_schema::<Post>` against the real migration.

Run: see the README quick start. In the UI, **Posts** supports search on title, a Published filter (All/Yes/No), sort
by id/title/published, 25 per page, create, edit, delete with confirmation.

`src/jobs.rs` and `Blog::run_workers` are a small background-job example (a `PostDigest` job that records the number of
published posts in the audit log), run by `blog worker` and covered by `tests/jobs.rs`; see
[Production setup](production.md).

Public (unauthenticated) endpoint, used by the benchmarks: `GET /api/posts` → newest 25 published posts as
`[{"id","title","content","published"}]`.

The admin's API description and Swagger UI are at `/admin/api/openapi.json` and `/admin/api/docs/` (after signing in); routes the blog adds itself,
such as `/api/posts`, are not part of that description.

Admin API example:

```bash
curl -c jar -H 'Content-Type: application/json' -d '{"username":"admin","password":"…"}' localhost:8000/admin/api/login
# -> {"user":{"username":"admin"},"csrf_token":"<64 hex>"}
curl -i -b jar -H "X-CSRF-Token: <token>" -H 'Content-Type: application/json' \
     -d '{"title":"Hi","content":"…","published":true}' localhost:8000/admin/api/models/posts/records
# -> 201, with an  ETag: "<32 hex>"  header
curl -b jar 'localhost:8000/admin/api/models/posts/records?sort=-id&filter.published=true&q=hi'
# updates and deletes must say which version they are based on (428 without, 412 if stale):
curl -b jar -X PATCH -H "X-CSRF-Token: <token>" -H 'If-Match: "<etag>"' -H 'Content-Type: application/json' \
     -d '{"published":false}' localhost:8000/admin/api/models/posts/records/1
```
