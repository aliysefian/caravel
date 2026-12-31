# Architecture Decision Records

Each ADR records one significant decision, its context, the alternatives considered and the consequences.
Status is one of **Accepted**, **Superseded**, or **Proposed** (not yet implemented).

| # | Title | Status |
|---|---|---|
| [0001](0001-workspace-and-crate-boundaries.md) | Native Rust workspace and crate boundaries | Accepted (amended by 0013, 0015) |
| [0002](0002-technology-stack-and-versions.md) | Technology stack and verified versions | Accepted |
| [0003](0003-model-api-compose-sea-orm-derive.md) | Model API: compose SeaORM's derive with `AdminModel` | Accepted |
| [0004](0004-explicit-registry-and-type-erased-adapters.md) | Explicit registry with type-erased adapters | Accepted |
| [0005](0005-explicit-migrations-only.md) | Explicit, version-controlled migrations only | Accepted (amended by 0019) |
| [0006](0006-admin-authentication-and-session-security.md) | Admin authentication, sessions, CSRF, rate limiting | Accepted |
| [0007](0007-embedded-admin-ui.md) | Embedded admin UI and release guard | Accepted |
| [0008](0008-cli-split.md) | CLI: project-side runner plus global tool | Accepted |
| [0009](0009-optimistic-concurrency.md) | Optimistic concurrency with ETag / If-Match | Accepted |
| [0010](0010-permissions-and-audit-log.md) | Per-model permissions and the audit log | Accepted |
| [0011](0011-postgresql-support.md) | PostgreSQL support | Accepted |
| [0012](0012-redis-shared-rate-limiting.md) | Redis for shared login rate limiting | Accepted |
| [0013](0013-background-tasks-with-apalis.md) | Background tasks with apalis | Accepted |
| [0014](0014-openapi-and-swagger-ui.md) | OpenAPI document and Swagger UI | Accepted |
| [0015](0015-native-rest-framework.md) | Native REST framework (`caravel-rest`) | Accepted |
| [0016](0016-rest-macro-feasibility-spike.md) | REST macro feasibility spike: no new macros | Accepted |
| [0017](0017-sqlite-pool-default.md) | Keep one SQLite connection by default | Accepted |
| [0018](0018-transactional-audit.md) | Transactional audit for managed writes | Accepted |
| [0019](0019-reviewable-makemigrations.md) | Reviewable `makemigrations`, never automatic schema mutation | Accepted |
| [0020](0020-groups-and-row-level-permissions.md) | Groups and row-level permission hooks | Accepted |
| [0021](0021-auth-crate.md) | A ninth crate, `caravel-auth`, for identity beyond the admin | Accepted |
| [0022](0022-release-and-publication.md) | Release and publication process | Accepted |
| [0023](0023-scheduler-and-jobs-dashboard.md) | Cron-style schedules and a jobs dashboard | Accepted |
| [0024](0024-templates-and-forms.md) | Templates and forms outside the admin (`caravel-web`) | Accepted |
| [0025](0025-field-permissions-and-time-limited-grants.md) | Field-level permissions and time-limited grants | Accepted, not built yet (after `v0.1.0`) |
| [0026](0026-composite-and-app-assigned-primary-keys.md) | Composite and application-assigned primary keys: not supported | Accepted |
| [0027](0027-plugin-points.md) | Plugin points with explicit registration | Proposed (waits for someone who needs it) |
| [0028](0028-media-files-and-uploads.md) | Media files, image and file fields, and uploads | Accepted |
| [0029](0029-accounts-on-public-pages.md) | Accounts on public pages and password recovery by email | Accepted |

Proposed records are preparation for the milestones in [../roadmap.md](../roadmap.md); the tasks they gate are listed in
[../tasks.md](../tasks.md). A Proposed ADR authorizes nothing: it becomes Accepted only after review and approval.
