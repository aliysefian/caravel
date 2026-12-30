# ADR-0028: Media files, image and file fields, and uploads

**Status:** Accepted (2026-12-29, at the maintainer's request for image and file fields, a media directory and uploads through
the REST framework). Extends ADR-0003 (model metadata), ADR-0009 (`If-Match`) and ADR-0015 (REST). No new crate.

## Context

Records could not have files. An application had to add its own column, its own multipart handler outside the framework's
permission, concurrency and audit rules, and its own way to serve the result. Uploads are also where web applications most often
become vulnerable: names that leave the directory, HTML or SVG served as a page of the site, bodies that fill memory.

## Decision

* **Metadata.** `#[admin(image)]` and `#[admin(file, accept = "pdf, txt")]` on an `Option<String>` give `FieldKind::Image` and
  `FieldKind::File`. The column (`varchar(200)`) holds a **storage key**. The field is optional because a record exists before its
  file does. `file` must name its extensions: accepting anything is not a default. `max_bytes` is 5 MiB unless set, at most 32 MiB.
* **Writing.** File fields are not editable: a JSON body that names one is refused like any read-only field. Only the upload
  endpoints write the key, so no client can point a record at a file it did not upload.
* **Endpoints.** One address per field: `GET`, `PUT` (`multipart/form-data` with one part, `file`) and `DELETE`
  `/{resource}/{id}/{field}` in a REST ViewSet, `/admin/api/models/{slug}/records/{id}/files/{field}` in the admin. They follow
  the record: same permission and scope as reading or partially updating it, `If-Match`, hooks, audit entry, and the
  answer to a write is the record with its new ETag. Nothing of a body is read before the caller is authorised.
* **Storage.** `caravel_http::media::Storage` is an object-safe trait with `put`, `get` and `delete`; `LocalStorage` is a media
  directory. The application passes it explicitly (`AdminSite::with_media`, `ViewSet::media`). Registering a model with file
  fields without a storage is an error at start-up.
* **Keys.** `{model}/{field}/{year}/{month}/{32 hex digits}-{name}.{ext}`: 128 random bits, and of the client's name only
  `[a-z0-9-]`. Every key is parsed against that form before it reaches the storage or the public route. A key is
  never reused, so it is also the ETag of the file.
* **Checks.** Images are recognised by their first bytes (PNG, JPEG, GIF, WebP); the client's name and `Content-Type` are ignored.
  SVG is refused, because it can contain scripts. `file` fields check the extension, and the content where it is one of the
  recognised formats or a PDF.
* **Serving.** Only images are `inline`; everything else is an attachment. No type that browsers run is ever sent, and every
  file carries `Content-Security-Policy: default-src 'none'; sandbox` and `nosniff`.
* **Public files.** `media::public_router(prefix, storage, fields)` serves the listed fields to everyone. It is opt-in per field,
  because such an address works whether or not the record is visible.
* **Limits.** The 1 MiB body limit and the 30 s timeout stay for everything but upload routes (`UploadRoutes`, 120 s). In REST the
  limit of a route is the `x-max-body-bytes` extension of its OpenAPI operation, so what is documented is what is enforced.
* **Order of effects.** Store the new file, commit the record, delete the old file. A write that fails deletes the new file. The
  write is always conditional on the record being unchanged, even where a resource makes `If-Match` optional: of two simultaneous
  uploads one is refused, and no file is left behind.

## Consequences

* A file is in memory once per request, at most 32 MiB. There are no range requests, so this does not suit video.
* A process that is killed between storing a file and committing, or a storage that fails to delete, leaves a file that nothing
  refers to. The same goes for rows deleted by the database (`ON DELETE CASCADE`) or by the application's own SQL. Nothing
  cleans up yet.
* A record is created first and gets its files afterwards; there is no combined multipart create.
* Images are stored as they come: no resizing, no re-encoding, no removal of metadata such as a photo's location.

## Rejected

* **Files in the database.** Simple backups, but every read goes through a pooled connection and the list queries carry them.
* **The path as a writable text field.** The shortest implementation, and it lets a client publish any stored file.
* **Trusting `Content-Type`, or guessing by extension for images.** Both are chosen by the client.
* **Streaming to disk.** Needs a second pass for the content check and cleanup of partial objects in every storage; not worth
  it below 32 MiB.
