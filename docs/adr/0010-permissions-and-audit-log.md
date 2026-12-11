# ADR-0010: Per-model permissions and the audit log

**Status:** Accepted

## Permissions
* Accounts are either **superusers** (everything, including the audit log) or restricted accounts holding explicit
  `(model slug, action)` grants, with actions `view`, `add`, `change`, `delete`. Grants are independent: `add` does not
  imply `view`.
* Stored in `admin_permissions` (unique per user/model/action, cascade on user delete); `admin_users.is_superuser` is new.
* Loaded on every request, so grants and revocations affect live sessions immediately (tested).
* Enforced in the API by the `model()` guard: unknown model **or** neither `view` nor the requested action → 404
  (existence not revealed); can view but lacks the action → 403. `GET /models` lists only viewable models and returns the
  caller's actions, which the UI uses to hide controls. Hiding is cosmetic; the server decides (e2e verifies a direct 403).
* Management is available to superusers in the admin UI and through `createuser`, `grant`, `revoke`, `permissions` (`--actions view,add,change,delete|all`).
  `grant` validates the model slug against the project's registered models (`Project::admin_site`), so typos fail loudly.
* Migration `m20260102_000000_caravel_admin_permissions_audit` adds the column with default **false** and then sets it
  **true for every account that already exists** — they were fully privileged before, and a deployment must not lock itself out
  (`migrations.rs::partial_state_resumes…`).

## Audit log
* Table `admin_audit_log` (time, user id, username, event, model, record id, JSON detail), no foreign key so entries outlive
  users. Events: `login`, `login_failed`, `logout`, `create`, `update` (field-level `{from,to}` diff), `delete` (full
  before-image), `user_created`, `superuser_created`, `permission_granted`, `permission_revoked`. CLI actions are recorded
  as actor `cli`.
* Never stored: passwords, session or CSRF tokens (asserted by a test that scans the whole log). String values are clipped
  to 1000 characters; usernames from failed logins to 150.
* Read-only API `GET /admin/api/audit?page&per_page` (newest first, superusers only) and an *Audit log* page in the UI.
  No update or delete path exists in the API.

## Retention
Old entries can be pruned (`prune_audit_log`, or `caravel worker --audit-retention-days N`). Deletion and its `audit_pruned` note are one
transaction. Pruning is opt-in; nothing deletes audit entries by default.

## Limitations (also in `docs/security.md`)
* Admin and REST model CRUD and account changes insert audit in the same transaction; an insert failure rolls back the change.
  Login/logout, CLI grants and custom actions writing their own SQL still log best-effort.
* **Not tamper-proof:** anyone with database write access can edit or delete rows; there is no hash chain or external sink.
* Retention is opt-in (see above); there is no rotation or export, no log of denied (403/404) attempts, and no per-record history view.
* A user holding `change` can read the record they edit only if they can also `view` it — by design, not prevented.
