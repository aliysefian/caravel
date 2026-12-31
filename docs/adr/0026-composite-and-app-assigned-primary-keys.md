# ADR-0026: Composite and application-assigned primary keys — decision record

**Status:** Accepted (2026-12-31). Closes task M6-04 in [docs/tasks.md](../tasks.md): neither is supported. The workaround is in
[docs/models.md](../models.md#primary-keys); the derive refuses such keys (`crates/caravel-orm/tests/ui/fail_composite_pk.rs`).

## Context

Caravel admin models support exactly one auto-increment integer **or** one framework-generated UUID primary key
(docs/known-issues.md). Two patterns are not supported:

* **Composite primary keys** — a key made of two or more columns (join tables modelled as first-class models,
  legacy schemas, some business keys).
* **Application-assigned primary keys** — the application (or the client) supplies the key value at create time
  (external system ids, imported data, business keys like an ISO country code), instead of the framework assigning
  it.

M6-04 must record a decision: support, or a documented "never".

## What actually depends on the current key model

The single-column, framework-assigned key is not an implementation detail — it is an invariant several subsystems
rely on:

1. **URLs and routing.** Admin routes are `/admin/api/models/{slug}/{id}` with one id segment; the UI deep links
   (`#/posts/42`) and the ETag/If-Match flow (ADR-0009) are keyed by it.
2. **Audit.** `admin_audit_log.record_id` is one `BIGINT` column (null for UUID keys, which live in `detail`); a
   composite key has no single-column home without a schema change.
3. **REST.** The `Pk` type is a single SeaORM value; `ModelPermissions`, `RowPolicy` scoping and viewsets all pass
   one key value around.
4. **Nested relation writes (M4-32).** The parent's primary key is injected into the child's foreign-key field —
   a single-column assumption in both the macro and the runtime.
5. **Migrations.** `makemigrations`/`check_schema` diff PK columns; SeaORM's own relation model keys foreign keys
   by single columns.
6. **Uniqueness races.** The framework's documented answer for a uniqueness conflict is the database constraint's
   generic response; that pattern extends to keys, but only for single-column ones.

Composite keys would touch all six, in both backends (SQLite and PostgreSQL), plus the macro, the UI and the docs —
for a pattern the framework's own docs already tell applications to avoid (model join tables as relation fields,
not as first-class models).

## Decision

### 1. Composite primary keys: **never supported — documented**

The framework records this as a deliberate "never", not a gap:

* docs/known-issues.md and docs/features.md state the invariant ("one auto-increment integer or one framework
  UUID primary key per model") and the supported alternative: a framework-assigned key plus a unique column (or
  unique index) carrying the business key. For true many-to-many join tables, the framework's answer stays
  SeaORM's relation fields (ADR-0003), not a first-class model with a composite key.
* The derive macro rejects a model whose primary key is not a single supported column at compile time (a trybuild
  case), so the "never" is enforced, not just documented.

### 2. Application-assigned primary keys: **never supported in v1 — documented, with a defined path**

* The alternative stays documented: a framework-assigned key plus a unique, server-validated business-key column
  (the same pattern ADR-0010 recommends for permissions: the framework assigns identity, the application owns
  meaning).
* If a concrete use case ever demands app-assigned keys, the bounded shape is: a single-column key the application
  supplies at create time, validated for presence and uniqueness server-side (422/409 with the standard error
  vocabulary), still one column so every invariant above survives. That is a future amendment to this ADR, accepted
  only with a real need — not speculative support now (the framework's standing rule: don't expand scope without
  approval).

## Alternatives considered

* **Support composite keys.** Rejected: touches routing, audit, REST `Pk`, nested writes, migrations, the macro and
  the UI in two backends, for a pattern with a documented workaround; it would also weaken the ETag/If-Match story
  (ADR-0009), which assumes one key value identifies a resource.
* **Support app-assigned keys now.** Deferred, not rejected: the bounded single-column shape above is the accepted
  future path if a real use case appears. Supporting it speculatively would add a key mode to the macro, the forms,
  the audit log and both REST surfaces without a benchmarked need.

## Consequences

* M6-04 closes as a decision record plus documentation; no runtime feature ships.
* known-issues.md / features.md gain the explicit invariant and the workaround, so the "never" is visible to users
  rather than silent.
* The macro gains a compile-time rejection (trybuild case) for unsupported key shapes — enforcement, not hope.
