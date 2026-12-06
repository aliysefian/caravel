# ADR-0014: OpenAPI document and Swagger UI

**Status:** Accepted

## Decision
* **Document:** `GET /admin/api/openapi.json`, OpenAPI **3.0.3**, generated at request time from the registered models'
  metadata. A static derive (utoipa's usual approach) cannot describe an API whose paths and schemas come from runtime
  registrations, so each model contributes its own concrete paths (`/models/posts/records`, …) and schemas (`Post`,
  `PostInput`, `PostPatch`, `PostPage`): `maxLength`, `readOnly`, `nullable`, required fields, the `sort` enum and the
  `filter.<field>` / `q` parameters all come from the same metadata that drives validation.
* **Per user:** the document needs a session and lists only the models and operations that user may use (like `GET /models`);
  the audit endpoint is documented only for superusers.
* **UI:** `utoipa-swagger-ui` (axum integration, **vendored** assets, so the build needs no network and the UI is inside the
  binary) at `/admin/api/docs/`, loading the document above. The page itself is static and public; the document is not.
* **CSP:** Swagger UI styles itself inline, so *only* `/admin/api/docs/**` allows `style-src 'unsafe-inline'`. Scripts stay
  `'self'`; every other route keeps the strict policy (tested).
* Authentication in the UI is the browser's session cookie: sign in at `/admin/` first. The `X-CSRF-Token` and `If-Match`
  headers are documented parameters.

## Evidence
`blog/tests/openapi.rs`: the document parses as typed OpenAPI 3.0 (`openapiv3` crate); every `$ref` resolves; operation ids are
unique; schemas match metadata; **every documented operation exists on the live router (no 404/405)**; each permission level
sees only its own operations; the CSP relaxation is confined to the docs. Playwright: Swagger UI loads with **no CSP
violations** and "Try it out" executes an authenticated request that returns 200.

## Limits
Application routes you add yourself (e.g. the blog's `/api/posts`) are not described. The security scheme is documentation only:
Swagger UI cannot set an HttpOnly cookie. No client generation has been tried.
