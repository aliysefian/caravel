# ADR-0025: Field-level permissions and time-limited grants

**Status:** Accepted (2026-12-31) as proposed, **to be built after `v0.1.0`**; nothing of it exists yet. Task M6-03 in
[docs/tasks.md](../tasks.md). The migration names below are taken by now: the new ones get the next free dates.

## Context

Grants today are `(user, model slug, action)` pairs (ADR-0010), bundled into named groups (ADR-0020), loaded on
every request through the single seam `caravel_auth::permissions::load` and enforced by the admin's `model()` guard
and REST's `ModelPermissions`. Two access-control questions the model cannot answer:

1. **Field level.** A grant says "may act on the `posts` model", not "may act on the *`body` field*". Applications
   that need column-level control (e.g. `salary` writable only by HR) currently hand-roll it in DTO validation or
   `RowPolicy`, which is per-row, not per-column, and is not shared between the admin and REST surfaces.
2. **Time.** A grant is permanent until revoked. Temporary access (contractors, on-call, break-glass) requires
   manual revocation that can be forgotten; there is no expiry concept anywhere in the identity schema.

Constraints inherited from the framework: server-side validation is the authority; both surfaces (admin and REST)
must enforce the same rules; migrations are explicit files with stable names; everything works on SQLite *and*
PostgreSQL; no global mutable registries; the `Permissions` load path is the one place every enforcement point
already flows through (ADR-0020), so anything enforced there is inherited by both surfaces for free.

## Decision

### 1. Time-limited grants: an `expires_at` on grant rows, enforced at load

* New migration `m20260105_000000_time_limited_grants` (stable name, never renamed once applied) adds
  `expires_at BIGINT NULL` — epoch **milliseconds**, the same unit as `admin_audit_log.at` — to
  `admin_permissions` (direct grants) and `admin_user_groups` (group memberships). Null means "no expiry", so every
  existing row and every existing grant stays valid unchanged.
* Enforcement is **at load**, in `permissions::load` / `groups::provenance_for_member`: a grant or membership with
  `expires_at` in the past is filtered out exactly like an absent one. Because permissions load per request (ADR-0020),
  expiry takes effect on the caller's very next request — no cache invalidation, no background sweeper, no cron job.
  Expired rows stay in the table as inert history; pruning them is a deliberate, auditable act (`grant --purge-expired`
  or a future maintenance job), never automatic (AGENTS.md: no destructive automation).
* The clock is the **server's** UTC clock. Client-supplied times are never trusted; there is no grace window and no
  client-clock skew compensation.
* CLI: `grant --expires <RFC 3339 | relative duration like 30d>`, `grant --no-expiry`, and the existing `revoke`
  unchanged. Grant/revoke audit entries record the expiry so the audit log answers "who gave what, until when".
* Admin API: the superuser-only grant endpoints accept and return `expires_at`; the UI shows it on the user's
  grants (expiry column, no new screen).
* Semantics: a grant is valid while `now < expires_at`; at equality it is already expired (exclusive upper bound,
  matching how the rate limiter treats windows).

### 2. Field-level permissions: field grants as *narrowings* of model grants

* New table `admin_field_permissions(user_id, model_slug, field, created_at)` via migration
  `m20260106_000000_field_permissions`, with the same explicit-delete-then-insert transactional style as groups
  (foreign keys declared for PostgreSQL, not relied on; deletes are explicit and transactional).
* **A field grant is not an independent permission.** It narrows an existing model grant: a field-level rule has an
  effect only if the caller already holds the corresponding model action, and it only ever *removes* writable fields.
  There is no way to gain access to a field that the model grant does not already open. Superusers bypass field
  rules exactly as they bypass model grants. This keeps the 404-hides-existence and fail-closed properties of
  ADR-0010/0020 intact: an unauthorized field is indistinguishable from a non-editable one.
* Groups get field grants the same way users do (`admin_group_field_permissions`), merged in the same `load` seam;
  a user's writable fields for a model are the intersection of every field rule that applies to them (direct and
  via groups), and **no rule at all means all fields** (the current behaviour, byte-for-byte).
* Enforcement point is the server-side write validation that already exists for generated admin and REST model
  writes: a field the caller may not write is rejected with the standard `ValidationErrors` shape (422, keyed by
  field name) — the same vocabulary the framework already uses for validation, so clients need no new error
  handling. Reads are **not** filtered in v1 (see open questions): hiding columns from list/detail responses would
  change every serialization path, and the write side is where the abuse risk lives.
* Field names are matched against the model's *editable* field list server-side; a rule naming an unknown or
  non-editable field is rejected at grant time (the CLI/API validates against the registered model, like
  `grant` already validates model slugs).

### 3. Tests

* Matrix tests on SQLite and PostgreSQL: expired direct grant; expired group membership; field narrowing on
  admin create/update/bulk; field narrowing on REST; "no rules = all fields" parity with today's behaviour;
  superuser bypass; grant-time validation of unknown fields; expiry boundary (`now == expires_at`).
* Hostile cases in `examples/blog/tests/{api,security}.rs` per the standing convention.

## Alternatives considered

* **Time-limited group *definitions* (whole bundle expires together).** Rejected as the primary mechanism: expiry
  belongs on the membership/grant rows, which is where revocation already lives; a bundle-level expiry would make
  one group's lifetime a property of its membership changes. Both are covered by putting `expires_at` on
  `admin_user_groups` rows.
* **A background sweeper that deletes expired grants.** Rejected: destructive automation (AGENTS.md), and load-time
  filtering already makes expiry effective per request. Inert rows are harmless and auditable.
* **Field-level as a standalone permission axis (a field grant without a model grant).** Rejected: it would
  multiply the grant matrix and create a path where a field is writable without the model action — exactly the
  kind of hole the fail-closed 404 semantics exist to prevent.
* **Read-side column hiding in v1.** Deferred to open questions below: it touches every serialization path (admin
  list/detail, export, REST responses, OpenAPI) and has no write-abuse analogue. If it is ever accepted it gets its
  own ADR amendment.

## Open questions for the maintainer

Accepted without changes, so the proposal above applies to each: only writing is restricted, groups are included, and memberships can expire.

1. Is write-side-only field enforcement (v1 scope above) the right cut, or is read-side column hiding required for
   M6-03 to be meaningful?
2. Should field grants be attachable to groups in v1, or users only (groups then follow in a later amendment)?
3. Expiry on group *memberships* is proposed alongside direct grants — confirm, or keep expiry user-direct only?

## Consequences

* The identity schema grows two tables and two columns; existing databases migrate forward with null expiry (no
  behavioural change) — the migration is additive and reversible only by the explicit `down` in the same file.
* `Permissions::load` gains a filter step; every enforcement point inherits it unchanged. The load path stays the
  single seam (ADR-0020), so no enforcement point can forget the new rules.
* Grant-management surfaces (CLI, admin API, UI) gain expiry and field arguments; the audit log records both.
* Known-issues grows an entry for field-level scope (write-side only, no read hiding in v1) until/unless open
  question 1 is decided.
