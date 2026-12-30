# REST error reference

Every error response from `caravel-rest` is an [RFC 9457](https://www.rfc-editor.org/rfc/rfc9457) Problem Details document:
`Content-Type: application/problem+json`.

```json
{
  "type": "urn:caravel:problem:validation-error",
  "title": "Validation failed",
  "status": 422,
  "detail": "The submitted data is invalid; see `errors`.",
  "code": "validation-error",
  "errors": { "title": ["This field may not be blank."] }
}
```
`type` is a URN built from `code`; `code` is stable and machine-readable; `errors` appears only for validation failures
(keys are DTO field names, `__all__` for messages not tied to a field). The schema is published as `Problem` in the OpenAPI
document and referenced by every 4xx/5xx response of every operation.

| Status | `code` | Raised when |
|---|---|---|
| 400 | `invalid-request` | malformed JSON, bad/unknown/duplicated query parameter, unsupported filter operator, bad `If-Match` syntax, page out of range |
| 401 | `authentication-required` | no credentials where required, or invalid/expired credentials (always, even on public endpoints) |
| 403 | `permission-denied` | policy or object-level denial, failed CSRF or `Origin` check |
| 404 | `not-found` | unknown route (inside the API prefix), unknown/unparsable id, object out of the caller's scope |
| 405 | `method-not-allowed` | the route exists but not for this method (the `Allow` header lists the methods that are served) |
| 406 | `not-acceptable` | the `Accept` header excludes every media type the operation produces; checked before the handler runs |
| 409 | `conflict` | unique/foreign-key violation caused by the request, or a business conflict you return (`RestError::Conflict`) |
| 412 | `precondition-failed` | `If-Match` does not match the current object |
| 413 | `payload-too-large` | body over the limit, or an uploaded file over the field's `max_bytes` |
| 415 | `unsupported-media-type` | body is not `application/json`, or an upload is not `multipart/form-data` |
| 422 | `validation-error` | the JSON is well-formed but invalid: unknown/read-only/NUL fields, wrong types, missing required fields, `Validate` failures |
| 428 | `precondition-required` | a write to an existing object without `If-Match` |
| 429 | `rate-limited` | **only if your handler returns `RestError::RateLimited`** (sets `Retry-After`); no built-in limiter |
| 500 | `internal-error` | anything unexpected. The body is always the same generic text; the cause is logged server-side only |

What is never in an error body: SQL, table or column names, connection strings, stack traces, parser positions, credentials,
file paths. (Tests assert this by breaking the schema underneath a running API.)

`RestError` converts from `ValidationErrors`, `AdapterError` and the HTTP crate's `ApiError`, so handlers can use `?` freely;
use `RestError::internal(e)` to log and return a 500 without leaking `e`, `RestError::field("name", "message")` for a one-field 422,
and `RestError::Conflict(message)` for a 409 (the message is shown to the client, so write it for them).
