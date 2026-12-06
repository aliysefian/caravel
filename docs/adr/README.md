# Architecture Decision Records

Each ADR records one significant decision, its context, the alternatives considered and the consequences.
Status is one of **Accepted**, **Superseded**, or **Proposed** (not yet implemented).

| # | Title | Status |
|---|---|---|
| [0001](0001-workspace-and-crate-boundaries.md) | Native Rust workspace and crate boundaries | Accepted |
| [0002](0002-technology-stack-and-versions.md) | Technology stack and verified versions | Accepted |
| [0003](0003-model-api-compose-sea-orm-derive.md) | Model API: compose SeaORM's derive with `AdminModel` | Accepted |
| [0004](0004-explicit-registry-and-type-erased-adapters.md) | Explicit registry with type-erased adapters | Accepted |
| [0005](0005-explicit-migrations-only.md) | Explicit, version-controlled migrations only | Accepted |
| [0006](0006-admin-authentication-and-session-security.md) | Admin authentication, sessions, CSRF, rate limiting | Accepted |
| [0007](0007-embedded-admin-ui.md) | Embedded admin UI and release guard | Accepted |
| [0008](0008-cli-split.md) | CLI: project-side runner plus global tool | Accepted |
| [0009](0009-optimistic-concurrency.md) | Optimistic concurrency with ETag / If-Match | Accepted |
| [0010](0010-permissions-and-audit-log.md) | Per-model permissions and the audit log | Accepted |
