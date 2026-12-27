# OpenAPI and Swagger UI for the REST API

**New to the API?** Start with [Build a REST API: a worked example](rest-tutorial.md). It shows each file to edit and how to
call the API. This page is the reference. In a scaffolded project the settings below go in the `rest_api` function in
`src/lib.rs`.

The OpenAPI **3.1** document is generated from the registered endpoints (the same values that create the Axum routes), so a
documented operation is a served route and vice versa (tested both ways for ViewSets; for function-based views the
`#[utoipa::path]` you write is the documentation, so keep `path`/method in sync with `routes!` — the build catches duplicates and
conflicts but cannot check that your handler's *schema* is truthful).

## Endpoints

| Default path | Content |
|---|---|
| `/openapi.json` | the document (policy-protected, see below) |
| `/docs/` | Swagger UI, **embedded in the binary** (`utoipa-swagger-ui` with vendored assets): no CDN, no Node.js at runtime or build time for the docs |

```rust
let config = RestConfig {
    docs: DocsConfig {
        enabled: true,
        ui_path: "/docs".into(),
        spec_path: "/openapi.json".into(),
        access: DocsAccess::Authenticated,   // Public | Authenticated (default) | Admin
    },
    ..RestConfig::default()
};
```
* `DocsAccess` protects **the document**; the Swagger UI page itself is static (no data) and is served whenever docs are enabled.
* `DocsConfig::disabled()` (or `enabled: false`) removes both: `/docs…` and `/openapi.json` answer 404. **Do this in production if
  the API description should not be reachable.** The blog example reads `BLOG_API_DOCS=off|public|authenticated|admin` for this.
* Only the docs subtree is served with `style-src 'unsafe-inline'` (Swagger UI styles itself inline); scripts stay `'self'`,
  and every other route keeps the strict CSP (tested).

## What is documented

Per operation: unique `operationId` (`posts_list`, `posts_publish`, …), tag (the model slug), summary and a description that includes the
effective access policy, path/query/header parameters (pagination, every allowlisted filter and operator, `ordering`, `search`,
`If-Match`), request body schema (`Create`/`Update`/`Patch` DTO with `readOnly`, `maxLength`, `additionalProperties: false`), success
status and schema (the page envelope is `<Response>Page`), `ETag`/`Location` headers, every error status with the `Problem` schema (406
wherever a success body is negotiated), and `security`. `HEAD` and `OPTIONS` are described in each path item's `description`, with the exact
`Allow` value, instead of as separate operations, which would double the document and every generated client. `info.version` is `RestConfig::api_version`; the URL version (`/api/v1`) is part of every path.

Security schemes: `sessionCookie` (apiKey in a cookie) and `csrfToken` (apiKey header `X-CSRF-Token`). State-changing operations
require both; safe ones the cookie; operations the policy opens to anonymous callers also list the empty requirement.

## Using Swagger UI

1. Sign in at `/admin/` (the browser then sends the `HttpOnly` session cookie with every "Try it out" request; Swagger UI cannot set it itself).
2. Open `/docs/`, click **Authorize**, paste the CSRF token (`GET /admin/api/session` returns it) into `csrfToken`.
3. Writes also need `If-Match`: copy the `ETag` header from a previous response. Without the token a write returns 403 (shown in the UI).

This flow is exercised by the Playwright test `e2e/tests/x-rest-docs.spec.ts` (no external requests, no CSP violations).

## Export

`caravel openapi export [-o file]` prints or writes the document without opening the database (resources are built with a
disconnected handle). A project enables it by overriding `Project::openapi()`; the blog's exported file is byte-for-byte the
document the server serves (tested).

## How the document is validated

`cargo test -p caravel-rest --test openapi` parses the document with an independent OpenAPI 3.1 implementation (`oas3`), checks that every
`$ref` resolves, operation ids are unique, every operation has tags/summary/responses, every path parameter is declared, every 4xx/5xx
is a `Problem`, every referenced security scheme exists and `csrfToken` is required exactly on state-changing operations, then
requests every documented operation from the live router. **Not done:** validation against the official OpenAPI JSON Schema or
Spectral rules, and client generation.
