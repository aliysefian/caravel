# Example: the blog

> The blog also exposes a REST API (`src/rest/`: serializers, permissions, services, views, urls) — see [REST framework guide](rest-framework.md).
> Public reads show published posts only; writes need the admin's grants; `POST /api/v1/posts/{id}/publish` is the only way to publish through REST.

`examples/blog` is the vertical slice.

| File | Role |
|---|---|
| `src/post.rs` | `Post` model: `id` (auto-increment), `title` (≤ 200), `content` (text), `published` (bool) |
| `src/note.rs` | `Note` model: the row-level permissions demo (ADR-0020) — `owner_id` + owner-only `NoteOwnerPolicy` |
| `src/comment.rs` | `Comment` model: visitors' comments on a post, plain text; in the admin for moderation, not in REST |
| `src/pages.rs`, `templates/`, `static/`, `build.rs` | the public front end ([web.md](web.md)): index, post page, comment form, and the account pages' templates (`templates/accounts/`) |
| `src/migrator/m20260101_000001_create_post.rs` | explicit migration creating `blog_posts` |
| `src/migrator/m20260104_000000_create_note.rs` | explicit migration creating `blog_notes` |
| `src/migrator/m20261227_000000_create_comment.rs` | explicit migration creating `blog_comments` (deleted with their post) |
| `src/migrator.rs` | admin migrations first, then the app's |
| `src/lib.rs` | `admin_site()` registers the models; `router()` merges the admin, REST, the public pages and a public read endpoint |
| `src/main.rs` | `caravel_cli::run::<Blog>()` |

`blog/tests/migrations.rs::model_metadata_matches_the_migrated_schema` runs `check_schema::<Post>` against the real migration.

Run: see the README quick start. In the UI, **Posts** supports search on title, a Published filter (All/Yes/No), sort
by id/title/published, 25 per page, create, edit, delete with confirmation.

`src/jobs.rs` and `Blog::run_workers` are a small background-job example (a `PostDigest` job that records the number of
published posts in the audit log), run by `blog worker` and covered by `tests/jobs.rs`; see
[Production setup](production.md).

## The public pages (`src/pages.rs`)

| Route | Answer |
|---|---|
| `GET /` | the 25 newest published posts |
| `GET /posts/{id}` | a published post, its 100 newest comments and the comment form; anything else is one and the same 404 |
| `POST /posts/{id}/comments` | stores the comment and redirects (303) to the post; mistakes are a 422 with the form filled in |
| `/accounts/sign-in`, `/accounts/sign-out`, `/accounts/reset-password` | for every account, staff or not ([web.md](web.md#sign-in-sign-out-and-forgotten-passwords)) |
| `/accounts/forgot-password` | mails a reset link; exists only with a mail server ([configuration.md](configuration.md)) |
| `GET /static/...` | the stylesheet and the icon, under names with a content hash ([web.md](web.md#static-files)) |

Anonymous visitors give a name; signed-in ones comment under their username, which the page marks "(signed in)". An address
may send 10 comments a minute (shared through Redis with `--redis-url`). `BLOG_RELOAD_TEMPLATES=true` re-reads the templates and
static files from disk in debug builds. Tested by `examples/blog/tests/pages.rs`, `tests/accounts.rs`, `tests/security.rs`, `e2e/tests/public.spec.ts` and `x-accounts.spec.ts`.

## The JSON endpoint and the admin API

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

## The REST API (`src/rest/`)

Laid out like a Django app. Guide: [rest-framework.md](rest-framework.md).

| File | Role |
|---|---|
| `src/rest/serializers.rs` | `PostCreate`, `PostUpdate`, `PostPatch` (with `Patch<T>`), `PostResponse`; **`published` is in none of the write DTOs**; the note DTOs (`owner_id` writable at create only) |
| `src/rest/permissions.rs` | `PublicReadGrantedWrite`: reads open, writes need the admin's `add`/`change`/`delete` grants |
| `src/rest/services.rs` | `check_publishable` (already published → 409, blank content → 422) |
| `src/rest/views.rs` | `PostResource` (`ModelResource`: explicit mappings, `scope` = published-only unless the caller holds `view`), `NoteResource` (default `ModelPermissions`, owner-only `scope`), the `publish` action, and the function-based `summary` view |
| `src/rest/urls.rs` | `RestRouter` registration: the ViewSet with its action, and `summary` in a nested router at `/blog` |
| `src/lib.rs` | `rest_api(site, docs)` builds the API from `site.authenticator()`/`site.audit_sink()`; `router()` merges it next to the admin and sets `session_cookie_path = "/"`; `Project::startup` loads the settings and gives them to `router()` |
| `src/settings.rs` | `BlogSettings`: `api_docs`, `reload_templates`, `media_dir`, `public_url` and `smtp`, from `BLOG_*` variables or `blog.toml` ([settings.md](settings.md)) |

Endpoints (all JSON; errors are Problem Details; writes need the admin session cookie, `X-CSRF-Token` and, for existing objects, `If-Match`):

```bash
curl -s localhost:8000/api/v1/posts                                   # anonymous: published posts only
curl -s -b jar -H "X-CSRF-Token: $CSRF" -H 'Content-Type: application/json' \
     -d '{"title":"Hello","content":"World"}' localhost:8000/api/v1/posts   # 201 + ETag + Location
curl -sI -b jar localhost:8000/api/v1/posts/1                          # ETag: "…"
curl -s -b jar -H "X-CSRF-Token: $CSRF" -H "If-Match: $ETAG" -X POST localhost:8000/api/v1/posts/1/publish
curl -s -b jar localhost:8000/openapi.json                              # OpenAPI 3.1 (sign in first); Swagger UI at /docs/
target/release/blog openapi export -o openapi.json                      # no database needed
```
REST and the admin read and write the same `blog_posts` rows (tested both ways, including each other's ETags and the audit log).

## Notes: the row-level permissions demo (ADR-0020)

`Note` (`/api/v1/notes` and the admin's `notes` model) is owner-only: a caller sees — and may write — only the notes
whose `owner_id` is theirs; superusers see everything. One definition, `note::owner_condition`, backs both surfaces:
the admin adapter enforces it through `SeaAdapter::with_row_policy` (`note::NoteOwnerPolicy`), and `NoteResource::scope`
applies the same condition to REST lists and lookups. A hidden row is indistinguishable from a missing one on every
verb — 404, never 412 — and anonymous callers match no row (fail closed). `owner_id` is writable at creation only
(REST: `NoteCreate` validates ≥ 1; the admin's create form too), and the policy's `on_create` hook refuses any owner but
the caller for non-superusers on both surfaces (422), so a user cannot plant notes on someone else. Ownership cannot
be transferred through the REST API; staff can reassign it through the admin, after which the former owner loses sight
of the note. Tested by
`examples/blog/tests/row_policy.rs` on both databases.

