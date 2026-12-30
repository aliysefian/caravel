# Files and images

A model field can hold an uploaded file. The admin gets an upload control, the REST API gets upload, download and delete
operations (with a file picker in Swagger UI), and the bytes go to a media directory or a storage of your own. Design and
trade-offs: [ADR-0028](adr/0028-media-files-and-uploads.md). The `blog` example uses everything on this page.

## 1. Declare the fields

```rust,ignore
#[admin(image)]
pub cover: Option<String>,
#[admin(file, accept = "pdf, txt, zip", max_bytes = 10_485_760)]
pub attachment: Option<String>,
```

| Attribute | Meaning |
|---|---|
| `image` | PNG, JPEG, GIF or WebP, recognised by content. `accept = "png, jpg"` narrows it |
| `file` | Any file with one of the extensions in `accept`, which is required |
| `max_bytes` | Largest upload; 5 MiB if absent, at most 32 MiB |

The type is always `Option<String>`: the record exists before its file. The column holds a storage key, so the migration
adds a nullable `varchar(200)`; `makemigrations` writes it for you:

```rust,ignore
.add_column(ColumnDef::new(BlogPosts::Cover).string_len(200).null())
```

## 2. Choose the storage

```rust,ignore
use caravel_http::media::{self, LocalStorage, Storage};

let media: Arc<dyn Storage> = Arc::new(LocalStorage::new("media"));

let site = AdminSite::new(db.clone(), config)
    .with_media(media.clone())            // before `register`
    .register(SeaAdapter::<post::Model>::new(db.clone()))?;

RestRouter::new().viewset(ViewSet::new(PostResource, db).media(media.clone()));
```

Both must get the same storage. A model with file fields and no storage is an error at start-up, not at the first upload.

The directory is created by the first upload. Keep it outside the source tree in production, include it in backups together with
the database, and give every server process the same one (a shared volume). For an object store implement `Storage`: three
methods, `put`, `get` and `delete`.

The blog reads its directory from `BLOG_MEDIA_DIR` or `media_dir` in `blog.toml` ([settings](settings.md)); the default is `media`
in the working directory.

## 3. Upload through the REST API

| Request | Needs | Answer |
|---|---|---|
| `GET /api/v1/posts/5/cover` | what reading the post needs | the file, or 404 |
| `PUT /api/v1/posts/5/cover` | what `PATCH` needs, with `If-Match` | the post, with its new `ETag` |
| `DELETE /api/v1/posts/5/cover` | the same | the post without the file |

The body of `PUT` is `multipart/form-data` with one part named `file`:

```bash
etag=$(curl -sI -H "Authorization: Bearer $TOKEN" https://example.org/api/v1/posts/5 | tr -d '\r' | sed -n 's/^etag: //Ip')
curl -X PUT -H "Authorization: Bearer $TOKEN" -H "If-Match: $etag" -F file=@sunset.png \
  https://example.org/api/v1/posts/5/cover
```

In Swagger UI (`/docs/`) open the *Upload the cover* operation, press *Try it out*, fill in the id and `If-Match`, choose a file and
execute. With a browser session the CSRF token goes into *Authorize*, as for every other write.

| Status | Reason |
|---|---|
| 400 | not exactly one part named `file`, or a malformed body |
| 413 | larger than `max_bytes` |
| 415 | not `multipart/form-data` |
| 422 | empty, a type that is not allowed, or content that does not match; `errors.file` says which |
| 412, 428 | the record changed, or `If-Match` is missing |

A JSON body cannot set the field; it is refused as read-only. What the response contains is up to your DTO. The blog returns the
public address of the cover and only whether there is an attachment.

## 4. Publish files

Downloads through the API and the admin follow the record's permissions. For pictures on public pages list the fields:

```rust,ignore
.merge(media::public_router("/media", media, &[("posts", "cover")]))   // inside `apply_base_layers`
```

```html
{% if post.cover %}<img src="/media/{{ post.cover }}" alt="">{% endif %}
```

**This route checks no permission.** An address contains 128 random bits and cannot be guessed, but whoever has it can read the
file, also while the post is unpublished. Caches keep public files for a day after they were deleted.

Do not point another web server at the media directory: it would send files without the headers that keep an uploaded file from
running as a page of your site.

## In the admin

The edit form shows each file with a preview or a link, and buttons to upload, replace and remove. These changes are saved at
once; other edits in the form stay as they are. For a new record, save it first and open it again.

## Your own upload endpoint

`media::Upload::read(request, max_bytes)` and `Upload::check(model, field)` are what the built-in endpoints use. Check the
caller first. The route also needs a larger body limit: `apply_base_layers_with_uploads` with `UploadRoutes`, or in a
`RestRouter` the OpenAPI extension `x-max-body-bytes` on the operation.

## Limits

* Files are read and written whole, at most 32 MiB; no range requests, so not for video.
* Images are stored as uploaded: no resizing, and metadata such as a photo's location stays in the file.
* Deleting a record through the admin or REST deletes its files. Rows deleted by `ON DELETE CASCADE` or your own SQL leave theirs
  behind, and so does a process killed in the middle of an upload. Nothing removes such files yet.
* There is no virus scan. `Storage::put` is a place to add one.
* Pages built with `caravel-web` forms cannot receive files yet.
