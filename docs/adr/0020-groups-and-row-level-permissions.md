# ADR-0020: Groups and row-level permission hooks

**Status:** Accepted

## Context

ADR-0010 gave Caravel per-user `(model, action)` grants: a superuser flag plus explicit grants, loaded on every
request, enforced by the admin's `model()` guard (404 when a model is invisible, 403 when the caller may view it
but lacks the action) and — through the same `Permissions`/`Principal` values — by REST's `ModelPermissions`.
The last M3 item is "groups/roles; row-level permission hook":

* **Groups.** An editor who must hold the same four grants on five models should not be granted them five times,
  and revocation should be one action, not five. Today there is no way to name a bundle of grants.
* **Row level.** Grants answer "may this user act on the `posts` model"; nothing answers "may this user act on
  *this row*" (authors editing their own records). REST resources already have a query-scoping hook
  (`ModelResource::scope` — the blog example uses it for published-only visibility); the admin has no equivalent,
  and the two APIs must not enforce object-level rules differently.

Constraints from AGENTS.md: no ninth crate without an ADR and approval (M4's `caravel-auth` is not approved yet),
so groups cannot live in a new crate; migrations need explicit stable names; everything must work on SQLite *and*
PostgreSQL; the server decides, tests prove it.

## Decision

### 1. Groups are named bundles of grants, owned by the admin

Three new tables, added by the admin migration `m20260103_000000_caravel_admin_groups` (stable name, reversible):

* `admin_groups(id, name unique, created_at)`
* `admin_group_permissions(group_id, model_slug, action)` — unique per `(group, model, action)`
* `admin_user_groups(user_id, group_id)` — unique per `(user, group)`

A group holds exactly the same vocabulary as a direct grant: `(model slug, action)` pairs from the existing four
actions. A group cannot confer superuser, cannot add actions, and cannot outlive its deletions (see below).
Group names follow the model-slug rule: 1–100 characters of `[a-z0-9_-]`.

**Effective permissions** = superuser ∪ direct grants ∪ the union of the grants of every group the user belongs to.
The merge happens in `Permissions::load`, the single place permissions are assembled; `Permissions`, the `model()`
guard, `Principal::can` and REST's `ModelPermissions` are unchanged and therefore inherit group grants for free.
Because permissions are loaded per request, creating a group, granting to it or removing a member takes effect on
the caller's very next request — tested, like ADR-0010's grant/revocation immediacy.

`deletegroup` removes the group's memberships and its grant rows **explicitly, in one transaction**, rather than
relying on foreign-key cascades: SQLite does not enforce foreign keys unless a connection turns them on, and the
framework must behave identically on both backends without a per-connection pragma.

**Management** is CLI-only in this slice: `creategroup`, `deletegroup`, `groupgrant`, `grouprevoke`, `addgroup`,
`removegroup` (project-side commands, forwarded by the global `caravel` tool), plus provenance in `permissions
--username` (which grants are direct, which come from a group). Group changes are audited (`group_created`,
`group_deleted`, `group_permission_granted`, `group_permission_revoked`, `group_joined`, `group_left`). The admin
UI's user page already shows the merged effective permissions (it renders `Permissions`), so group-derived grants
are visible there immediately. *Follow-up done 2026-12-13:* the superuser-only admin API (`/admin/api/groups`,
`If-Match`, transactional audit) and a Groups page in the UI manage groups too; both go through this module.

**Relation to M4.** When the `caravel-auth` crate arrives it may adopt these tables or front them with an
abstraction; the enforcement seam (`Permissions::load`) stays the same, so nothing in the API layer changes.

*Alternatives rejected:* roles with actions beyond the four (no consumer, would invent vocabulary before M4 needs
it); groups inside the ninth crate now (would block M3 on an unapproved crate); permissions as a JSON blob (no
integrity, unqueryable, hostile-input surface for free).

### 2. Row-level policies are application-supplied and enforced at the adapter boundary

`caravel-core` gains a small module:

```rust
pub enum RowOp { Read, Write }
pub struct RowCaller { pub is_superuser: bool, pub user_id: i64, pub username: String }
pub trait RowPolicy: Send + Sync + 'static {
    fn condition(&self, caller: &RowCaller, op: RowOp) -> Option<Condition>;
}
```

A policy returns a SeaORM `Condition` (or `None` = no restriction) for a caller and operation; building it is the
application's job, so object-level rules stay application code — consistent with "server-side validation is the
authority" and with REST's existing `ModelResource::scope` hook.

**Enforcement point: the `ModelAdapter` boundary**, the one chokepoint every admin request passes through. The
trait methods that touch existing rows take a `RowCaller`: `list`, `export`, `get`, `get_in`, `lookup` (Read) and
`update`, `update_in`, `delete`, `delete_in` (Write). `create`/`create_in` are **not** row-filtered: a row that
does not exist yet has no row-level identity; creation is governed by field validation and the application (see
known issues for deriving ownership server-side). `SeaAdapter` applies the policy: reads AND the condition into
the SELECT (pagination, `total` and ordering stay correct on both backends), mutations add it to the WHERE clause,
so a row the policy hides is indistinguishable from a missing row: **404 everywhere, including a stale `If-Match`**
(412 would confirm the row exists). Superusers bypass policies, exactly as at model level.

**Wiring travels with the adapter**: `SeaAdapter::new(db).with_row_policy(policy)`. The same `Arc<dyn RowPolicy>`
can be passed to a REST resource's `scope()`; the framework does not inject policies into REST resources because
those are application-defined (`ModelResource::scope` is their row-level hook, and the blog example demonstrates
sharing one policy between the admin adapter and a resource).

**Demo and matrix:** the blog example gains a `notes` model (`owner_id`, `body`) registered with an owner-only
policy, giving hostile-case tests through the real HTTP stack on both backends: lists never contain another
user's notes and `total` stays correct; retrieving/updating/deleting one is 404; a client that sets someone
else's `owner_id` creates a row it can no longer see (self-defeating input, not an escalation); superusers see all.

*Alternatives rejected:* post-fetch filtering in the admin (breaks `total` and page semantics — the exact class of
bug ADR-0017 warns about); a policy registry keyed by slug inside `AdminSite` (REST could not reach it without
depending on the admin, violating ADR-0015's boundary); deriving object permissions from the macro (ADR-0016
rejected derive-generated policies; row rules stay explicit code).

## Consequences

* Group management is available from the CLI and from the admin API/UI (follow-up done); the UI's user screens still show direct grants only.
* `Permissions::load` costs one extra query per authenticated request when the user belongs to no group is
  avoided (membership is loaded first; group grants are queried only when membership is non-empty).
* Row-invisible rows answer 404 (never 403), including on writes with a stale `If-Match`: existence is not revealed,
  consistent with ADR-0010's matrix.
* Row policies govern existing rows only; `create` is unrestricted at row level. Applications that must derive
  ownership server-side need a request-context create hook — a future decision, not this slice. *Superseded by the
  amendment below.*
* REST row-level enforcement remains the resource's `scope()` hook (application-wired, as it already is for
  published-only visibility); the framework guarantees the admin side and the shared policy type, not injection.
* Migration names are persisted in user databases: `m20260103_000000_caravel_admin_groups` is final.

## Verification

* Groups: effective grants (direct ∪ group), immediate effect of revoke/deletegroup on live sessions, cascade-free
  deletegroup, hostile group names, the 401/403/404 matrix unchanged, CLI commands + audit events (SQLite and
  PostgreSQL).
* Row level: adapter-level and HTTP-level tests on both backends — list filtering with correct `total`, export
  under the same policy, get/update/delete of foreign rows → 404 (stale `If-Match` included), superuser bypass,
  the blog `notes` demo through the real router.

## Amendment (2026-12-13): the create hook (task M4-31)

The "future request-context create hook" named under *Consequences* is now part of this decision, without a new
crate or macro:

* `RowPolicy` gains a defaulted method, `on_create(&self, caller: &RowCaller, values: &mut JsonMap) ->
  Result<(), ValidationErrors>`. It runs after field validation of the payload and **before** model validators,
  `clean()`, uniqueness checks and the insert, so values it sets are validated like client values. It may override
  or insert editable values (for example `owner_id = caller.user_id`) or reject the request with field errors (422).
  Primary-key and read-only fields cannot be set through it. Superusers bypass it, as they bypass `condition`.
  Existing policies compile unchanged (the default accepts everything).
* `ModelAdapter::create` and `create_in` now take a `RowCaller`, like every other row-touching method; the admin
  passes the session's caller. This is a breaking change to the adapter trait (pre-1.0, no external implementors known).
* REST resources opt in with `ModelResource::row_policy() -> Option<&dyn RowPolicy>`; the generated create handler
  then runs the same hook after `before_create`. The framework still does not inject policies into `scope`.
* The shared helper `caravel_core::apply_create_policy` implements the superuser bypass once for both surfaces.

The blog's `NoteOwnerPolicy` uses it to refuse a foreign `owner_id` from non-superusers with a 422 on both the admin
and REST, replacing the earlier "self-defeating input" behaviour described in §2. Verified on SQLite and PostgreSQL:
`examples/blog/tests/row_policy.rs` (`create_hook_refuses_foreign_owners_on_both_surfaces`) and
`crates/caravel-orm/tests/crud.rs` (override, validators after the hook, superuser bypass).

