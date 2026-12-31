# Feature matrix

Status values: **Done** (implemented and covered by the listed tests), **Partial** (works with the stated gap),
**Planned** (not started; see [roadmap.md](roadmap.md)). Nothing marked Done is mocked.

## Models and data

| Feature | Status | Notes / evidence |
|---|---|---|
| `#[derive(AdminModel)]` on a SeaORM entity | Done | ADR-0003; `orm/tests/crud.rs`, `orm/tests/ui/` |
| Field types `i32`, `i64`, `String`, `bool`, `Option<_>` | Done | compile-pass and compile-fail coverage |
| Dates, times, UTC date-times, decimals, enums, UUIDs, JSON | Done | derive, validation, typed persistence, admin UI and query/OpenAPI metadata; `orm/tests/field_types.rs` on SQLite and PostgreSQL |
| Integer and UUID foreign keys in the admin | Done | model metadata, permission-checked selector and labels, schema checks and relation fixtures on both databases |
| Nested relation writes | Done | `#[admin(nested = "child_slug")]` (repeatable); create-only, depth-1, bounded, FK injected server-side, one transaction and one audit row per record; `blog/tests/{api,security,openapi}.rs` on both databases |
| `max_length`, `text`, `blank`, `read_only`, `label` | Done | `docs/models.md` |
| Composite and application-assigned primary keys | Not supported, by decision | ADR-0026; use a framework key and a unique column ([models.md](models.md#primary-keys)). Refused at compile time: `orm/tests/ui/fail_composite_pk.rs` |
| Single-field and composite uniqueness validation/schema checks | Done | transaction-aware preflight plus database constraints; `validators.rs` on both databases |
| Ranges, regex, custom field validators and model clean hooks | Done | derive-time rule checks; shared admin/REST model-write pipeline; `core`, trybuild, ORM and REST tests |
| Explicit migrations (`migrate`, `--status`) | Done | ADR-0005; `blog/tests/migrations.rs` |
| Reviewable `makemigrations` / schema diffing | Done | `blog/tests/cli.rs` on SQLite and PostgreSQL; emits files only, with guarded manual review for destructive changes (ADR-0019) |
| Schema-vs-metadata check (`check_schema`) | Done | opt-in per model. CHECK constraints and triggers cannot be derived from metadata: `check_table_rules` compares them with the list you declare; `orm/tests/constraints.rs` on both databases |
| SQLite | Done | WAL for file databases |
| PostgreSQL | Done | ADR-0011. The Rust suite runs on PostgreSQL 16, 17 and 18, smoke and browser tests on 17. Older versions untested |
| MySQL / MariaDB | Planned | roadmap M4, P2 (task M4-24) |

## Admin API

| Feature | Status | Notes / evidence |
|---|---|---|
| Model discovery and metadata | Done | filtered by permissions; `blog/tests/api.rs`, `permissions.rs` |
| List: pagination (≤ 100/page) | Done | `pagination_sorting_filtering_search` |
| Cached list totals (M6-06) | Done | in-process TTL cache with bounded staleness; framework writes invalidate it; `examples/blog/tests/perf.rs` |
| Allowlisted sort, exact/multi-value and range filters, backend full-text search | Done | FTS5 / `tsvector`, bound values and injection regressions; substring fallback without opt-in; relevance-ranked admin list results (M6-06; `perf.rs`) |
| Persisted admin column chooser | Done | per-model selection, unknown saved fields discarded, primary key retained; Playwright |
| Create / retrieve / replace / patch / delete | Done | `full_crud_lifecycle` |
| Structured 422 validation errors | Done | `invalid_input_is_rejected_with_structured_errors` |
| Mass-assignment and unknown-field rejection | Done | same |
| Optimistic concurrency (ETag / If-Match, atomic) | Done | ADR-0009; `blog/tests/concurrency.rs` |
| Safe error bodies (no SQL / internals) | Done | `errors_do_not_leak_internals` |
| Bulk update/delete | Done | 1–100 unique ids with per-row ETags; atomic permission, validation and audit pipeline; admin confirmation UI and REST ViewSet endpoints |
| Export (CSV/JSON) | Done | `GET /models/{slug}/export`: permission-checked (View), streaming response, capped at 10 000 records with `X-Caravel-Truncated`; RFC 4180 CSV or JSON; SQLite + PostgreSQL |
| Read caching (`If-None-Match` / 304) | Done | admin and REST retrieve tests; weak/list/wildcard matching |
| OpenAPI 3.0 document, generated from model metadata, per user | Done | ADR-0014; `blog/tests/openapi.rs` (valid, refs resolve, every operation exists on the live router) |
| Swagger UI (embedded, `/admin/api/docs/`) | Done | Playwright: loads with no CSP violations; *Try it out* returns 200. Application routes you add are not described |

## REST framework (`caravel-rest`, ADR-0015)

Evidence paths: `crates/caravel-rest/tests/{viewset,listing,routing,openapi}.rs` (framework, real database), `examples/blog/tests/rest.rs`
(through the admin's real sessions), `e2e/tests/x-rest-docs.spec.ts` (browser), `scripts/smoke.sh` (release binary), `bench/` (one endpoint).

| Feature | Status | Notes / evidence |
|---|---|---|
| Typed Create/Update/Patch/Response DTOs; models never serialized | Done | `crud_round_trip`, `document_describes_the_contract` |
| Server-side validation with field-level errors; custom `Validate` | Done | `validation_errors_are_structured_problems` |
| Mass-assignment protection (unknown / read-only / NUL fields refused) | Done | `mass_assignment_is_refused_not_ignored`, `publishing_is_only_possible_through_the_action` |
| PATCH distinguishes missing / `null` / value | Done | `patch_distinguishes_missing_null_and_value`, `patch_semantics_and_validation` |
| Function-based views (`Caller`, `Body<T>`, `routes!`) | Done | `function_based_views_get_the_same_authentication`, blog `summary` |
| Generic views (`ListApiView` … `RetrieveUpdateDestroyApiView`) | Done | `generic_views_expose_only_their_operations` |
| ViewSet with six CRUD operations, hooks, custom actions | Done | `custom_actions_share_the_crud_pipeline`, blog `publish_action` |
| `RestRouter`: prefix, version, nesting, trailing-slash mode, conflict + duplicate-id detection | Done | `route_conflicts_are_detected_at_build_time`, `prefix_version_and_nesting`, `trailing_slash_modes` |
| Routes and OpenAPI from one registration | Done | `every_documented_operation_is_served` (both directions for ViewSets) |
| Page-number pagination, max page size, overflow-safe | Done | `pagination_boundaries`, `pages_partition_the_result_set_without_overlap` |
| Allowlisted filters (+ range/contains operators), ordering, search; SQL parameters; LIKE escaping | Done | `filters_and_operators`, `invalid_filters_are_rejected_with_400`, `ordering_is_allowlisted_and_deterministic`, `like_wildcards_in_client_input_are_literals`, `sql_injection_attempts_are_inert` |
| Policies `AllowAny`, `IsAuthenticated`, `IsAdmin`, `IsAdminOrReadOnly`, `ModelPermissions` (default, deny by default) | Done | `permission::tests`, `grants_are_the_admins_grants` |
| Object-level permission and query scoping (before count/pagination) | Done | `object_level_permission_blocks_writes_but_not_reads`, `query_scoping_applies_before_counting_and_pagination`, `anonymous_callers_see_only_published_posts` |
| Admin sessions + CSRF/Origin for REST; revoked grants and deactivated users take effect immediately | Done | `authentication_and_csrf`, `deactivated_users_lose_rest_access_immediately` |
| `If-Match` (428/412), atomic conditional writes, admin-compatible ETags, audit entries | Done | `conditional_writes`, `crud_lifecycle_persists_to_the_database_the_admin_uses`, `writes_appear_in_the_admin_audit_log` |
| RFC 9457 Problem Details; no internal detail | Done | `error::tests`, `internal_errors_do_not_leak`, `hostile_input` |
| OpenAPI 3.1 document (parameters, schemas, errors, security, ids, versions) | Done | `document_is_valid_openapi_31`; parsed by `oas3` and validated against the pinned official OpenAPI 3.1 JSON Schema in CI |
| Generated TypeScript client | Done (example) | M4-15: `examples/blog-client` — types from the exported document, typechecked negative cases, CRUD/401/403/412/422/428 against the release binary in CI |
| Embedded Swagger UI (`/docs`), configurable paths, access policy, can be disabled | Done | `docs_access_policies`, `docs_can_be_disabled`, `swagger_ui_is_embedded_and_needs_no_network`, Playwright `x-rest-docs.spec.ts` |
| No N+1 queries | Done | `query_count_is_constant_no_n_plus_one` |
| PostgreSQL | Done | the whole suite on PostgreSQL 17, repeated several times while debugging (this found two real bugs; ADR-0015) |
| CLI: `startapp`, `openapi export` | Done | `scaffold_e2e` (generated app compiles, serves REST), `blog/tests/cli.rs` |
| Bearer / API-key authentication | Done | `caravel-auth` `tokens` (`BearerAuthenticator`, hashed at rest, expiring, revocable, rate-limited issuance); `blog/tests/tokens.rs` on SQLite + PostgreSQL; admin UI and CLI management (M4-05): `blog/tests/cli.rs`, Playwright `m4-tokens.spec.ts`; declared in the OpenAPI document when the authenticator accepts it (`every_documented_operation_accepts_the_documented_bearer_scheme`). OAuth is still open |
| Account recovery: admin-issued single-use reset tokens | Done | `caravel-auth` `resets` (hashed at rest, one-hour server-fixed TTL, atomic single-use claim, supersede on issuance); admin API issue/exchange (`blog/tests/resets.rs`) and CLI `resetpassword` (`blog/tests/cli.rs`) on SQLite + PostgreSQL. No screen in the admin to issue one |
| Sign-in, sign-out and password recovery by mail on public pages; optional email address per account | Done | ADR-0029 (M5-13, M5-14): `AccountPages`, `AdminSite::accounts()`, also for accounts without `is_staff`; two-factor login included; no account enumeration; `blog/tests/{accounts,accounts_logging}.rs` on both databases, Playwright `x-accounts.spec.ts`. Mail is opt-in, addresses are not verified |
| CORS, per-endpoint rate limiting | Done (opt-in) | explicit origins; `RouteLimit` per method/path via process-local or Redis `RateLimit`; SQLite + PostgreSQL tests |
| `HEAD`, `OPTIONS` (`Allow`) and `Accept` negotiation (406) | Done | M4-33: `negotiation::tests`, `options_lists_the_served_methods_without_authentication`, `head_answers_like_get_without_a_body`, `unsupported_accept_is_406_before_anything_happens`; blog `options_and_refused_accept_headers_cost_no_query_and_reveal_no_draft`. JSON is the only built-in representation |
| Limit/offset and primary-key cursor pagination | Done | bounded inputs, followable links, hostile boundary tests and matching OpenAPI parameters |
| Related-object serializers | Done | explicit `include=` allowlist, one batch serializer call per page, scoped related queries, scalar-id writes and hostile-input coverage in `related.rs` |
| Bulk update/delete | Done | generated `PATCH`/`DELETE /{resource}/bulk`; Patch DTO, scope/object permission, hooks, per-row ETags and audit; all-or-nothing transaction |
| DTO/ViewSet derive macros | Rejected for now | ADR-0016 |
| Garde / Validator integration | Not adopted | ADR-0015 (one validation vocabulary: `ValidationErrors`) |
| Authenticated / write benchmarks | Partial | short Caravel-only SQLite samples; the admin, not REST, is compared with Django on PostgreSQL (`bench/README.md`) |

## Application services

| Feature | Status | Notes / evidence |
|---|---|---|
| Email: `Mailer` trait, in-memory and SMTP backends | Done (opt-in) | `caravel_core::mail`, SMTP behind the `smtp` feature; hostile input in `caravel-core/tests/mail.rs`; dialogue, TLS verification, missing STARTTLS, timeouts and redaction in `mail_smtp.rs` (in-process server, never a real one). The framework itself mails password reset links only. [email.md](email.md) |
| Cache: in-memory and Redis, explicit keys and TTLs, `get_or_compute` | Done (opt-in) | `caravel_http::cache`; one behaviour suite on memory, `redis://` and `rediss://` in `caravel-http/tests/cache.rs`; never used by the framework itself. [cache.md](cache.md) |
| Typed application settings (TOML file + environment), checked before the database opens | Done | `caravel_core::settings`, `Project::startup`; `core/tests/settings.rs`, and the real binary in `blog/tests/cli.rs`. [settings.md](settings.md) |
| HTML templates, pages and urlencoded forms outside the admin | Done | `caravel-web` (ADR-0024): escaping by default, CSRF, field errors and re-display; `caravel-web/tests/{web,logging}.rs`, `blog/tests/pages.rs`, Playwright `public.spec.ts`. [web.md](web.md) |
| Image and file fields, uploads through the admin and REST, media directory | Done | ADR-0028: content checked against the extension, per-field size limit, `If-Match` and audit, a storage trait; `blog/tests/media.rs` on both databases, `caravel-http` media tests, Playwright `x-files.spec.ts` (also uploads through Swagger UI). Limits in [media.md](media.md) |
| Static files embedded in the binary, under content-hashed names cached for a year | Done | M5-04: `StaticFiles` and `{{ static("…") }}`; ETag, no traversal, SVG and HTML never open as pages; `caravel-web/tests/static_files.rs`, `blog/tests/pages.rs`, `scripts/smoke.sh`, Playwright `public.spec.ts`. No compression or range requests; `url()` in stylesheets is not rewritten |
| Form derive, forms with files in `caravel-web` | Planned | not started |
| Test data: model factories and JSON fixtures | Done | `caravel_orm::testing::{Factory, Fixtures}` on both databases; `caravel-orm/tests/{factories,fixtures}.rs`, used by the blog's tests. [development.md](development.md) |

## Admin UI

| Feature | Status | Notes / evidence |
|---|---|---|
| Login, logout, session restore on reload | Done | e2e `auth.spec.ts` |
| Model navigation (sidebar; drawer on mobile) | Done | e2e `responsive.spec.ts` |
| Searchable, sortable, paginated tables | Done | e2e `posts.spec.ts` |
| Dynamic create/edit forms from metadata | Done | one `RecordDialog` for every model |
| Server validation shown per field (`aria-invalid`, `aria-describedby`) | Done | e2e |
| Delete confirmation | Done | e2e |
| Page selection and bulk update/delete confirmation | Done | fresh per-row ETags, atomic server operation; e2e `posts.spec.ts` |
| "Select all matching" for bulk update/delete, at most 100 records | Done | the set is counted and guarded by an ETag; `blog/tests/{api,security,concurrency}.rs`, e2e `x-bulk-matching.spec.ts` |
| Loading / empty / error states | Done | e2e, Skeleton + Alert components |
| Conflict after a concurrent edit: compare both versions field by field and merge | Done | e2e `x-conflicts.spec.ts` (two real sessions) |
| Permission-aware controls | Done | cosmetic; the server decides. e2e `x-permissions.spec.ts` |
| Audit log page (superusers) | Done | filters by username, model, event and time range; `blog/tests/api.rs`, e2e `x-audit-filters.spec.ts` |
| Deep links to a record, dirty-form warning | Done | `m2-admin-ui.spec.ts` |
| User / permission management screens | Done | `m2-accounts.spec.ts`; superusers only |
| Group management screen | Done | `m4-groups.spec.ts`; superusers only; grants and members replaced together under `If-Match` |
| Dark mode | Done | persisted theme toggle; `m2-admin-ui.spec.ts` |
| Internationalisation | Planned | roadmap M5 (task M5-08) |
| Embedded in the binary, no Node at runtime | Done | ADR-0007; `admin/tests/assets.rs`, `scripts/smoke.sh` |

## Security

| Feature | Status | Notes / evidence |
|---|---|---|
| Argon2id password hashing | Done | library default parameters |
| Hashed server-side sessions, idle + absolute expiry | Done | `sessions_expire_server_side` |
| HttpOnly / SameSite=Lax cookies, `Secure` behind TLS | Done | `login_logout_and_session_cookie_attributes` |
| CSRF token + Origin check; JSON-only content type | Done | `csrf_is_required_for_every_state_changing_request` |
| Login rate limiting (per user, per IP) | Done | per process by default; **shared across instances with Redis** (ADR-0012; atomic, tested with two instances and 60 concurrent attempts). Redis connections can be TLS (`rediss://`, verified against the system trust store) |
| No default credentials | Done | `account_creation_rules` |
| Per-model permissions, superusers | Done | ADR-0010; `blog/tests/permissions.rs` |
| Staff accounts gate `/admin/` | Done | ADR-0021 (M4-03): a valid session of a non-staff account is 403 on every admin route but logout; `is_staff` defaults false for `createuser` (`--staff` to open the admin), existing accounts are backfilled to staff by migration `m20260104_000000_caravel_admin_is_staff`; REST policies unaffected |
| Audit log | Partial | model CRUD and account writes atomic; login/logout and CLI best-effort, not tamper-proof. **Retention** via `worker --audit-retention-days` (ADR-0013) |
| Background jobs (Redis-backed, retried, at-least-once) | Done | ADR-0013: apalis + `caravel worker`; built-in session purge and audit pruning; your own jobs through `Project::run_workers`. Declared cron schedules (`Project::schedules`, ADR-0023): one enqueue per tick across instances. Jobs dashboard in the admin (superusers; ADR-0023, M4-22): queues/runs/schedules, retry/cancel mutations (`If-Match`, rate-limited, audited best-effort) |
| Security headers (CSP, nosniff, frame-ancestors none…) | Done | `security_headers_on_every_response` |
| Body size limit, request timeout | Done | `oversized_bodies_are_refused` |
| Localhost-only default, `--behind-tls-proxy` gate | Done | `cli.rs`, smoke test |
| TLS in-process | Planned (maybe never) | a reverse proxy is the intended design |
| Password change / reset | Done | current-password self change and superuser reset; old sessions revoked |
| Two-factor login (TOTP, recovery codes) | Done (opt-in per account) | ADR-0021, M4-06: `blog/tests/{totp,totp_logging,cli}.rs` on both databases, Playwright `m4-totp.spec.ts`. Secrets are stored in plaintext; it cannot be made mandatory; no passkeys |
| Groups; row-level permission hook | Done | ADR-0020: groups merged in `Permissions::load`, managed by CLI and by the superuser-only admin API/UI (`/groups`, `If-Match`, transactional audit; `security.rs` matrix on both databases, Playwright `m4-groups.spec.ts`); application-supplied `RowPolicy` enforced at the `ModelAdapter` boundary (hidden rows are 404, never 412); its `on_create` hook derives or rejects values from the caller on admin and REST creates (`row_policy.rs`, `orm/tests/crud.rs`). Field-level rules: no |
| `cargo audit` / `npm audit` in CI | Implemented | CI audits the Rust lockfile and both npm lockfiles; documented build-time exceptions for the docs site |

## Tooling

| Feature | Status | Notes / evidence |
|---|---|---|
| `caravel new` scaffold | Done | path dependencies; admin, REST, a public page with template and stylesheet, typed settings and a test; `scaffold_e2e` compiles, tests, migrates and serves the result |
| `caravel runserver --reload` | Done (Linux, macOS) | M5-12: rebuilds and restarts on a change, keeps the old server while a build fails, leaves no process behind; `caravel-cli/tests/reload.rs`, `scaffold_e2e` |
| Project commands (`migrate`, `runserver`, users, permissions) | Done | `blog/tests/cli.rs` |
| Global tool forwards project commands | Done | runs `cargo run -- <cmd>` in the current directory |
| Published crates (crates.io) | Planned | roadmap M4 (ADR-0022 accepted, tasks M4-10…13) |
| CI workflow | Done | frontend, Rust on SQLite, PostgreSQL 16/17/18 and Rust 1.98, macOS, Windows (SQLite only), release smoke on both databases, browser tests on both databases; fails if a service-backed test is skipped (except on Windows). All jobs green on 2026-12-30 ([run](https://github.com/aliysefian/caravel/actions/runs/52677164687)); the workflow did not run between 2026-12-09 and 2026-12-13 (unparsable file, now guarded by `scripts/check-workflows.py`) |
| Benchmark harness | Done | measured results with environment details in `bench/README.md`; the SQLite-pool anomaly is explained (ADR-0017). `bench/admin.sh` compares the signed-in admin, lists and creates, with an equivalent Django admin on SQLite and PostgreSQL (M4-25) |
| Release process, MSRV policy | Partial | Rust 1.98 declared and checked in CI; version/MSRV policy accepted (ADR-0022, CONTRIBUTING.md); publication is M4 (tasks M4-11…13) |
