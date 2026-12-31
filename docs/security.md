# Security

Caravel is **pre-alpha and has not been independently reviewed or penetration-tested.** The controls below are
implemented and covered by the tests named; the limitations are real.

## Deployment model

* Default: binds `127.0.0.1`, plain HTTP, intended for local development and trusted-network use.
* Non-loopback binds are **refused** unless `--behind-tls-proxy` is passed. The flag is an *assertion* that a
  TLS-terminating reverse proxy fronts the process; it also sets `Secure` on the session cookie. The process cannot
  verify the assertion. Without TLS, credentials and sessions cross the network in clear text.
* Authentication is always on. There are no default credentials; the first administrator is created with
  `createsuperuser`.

## Implemented controls (and where they are tested)

| Control | Test |
|---|---|
| Argon2id password hashes, no plaintext, 12-char minimum | `security.rs::passwords_are_stored_as_argon2id`, `account_creation_rules` |
| Session tokens hashed at rest; HttpOnly/SameSite=Lax cookies; server-side idle + absolute expiry; logout/deactivation | `login_logout_and_session_cookie_attributes`, `sessions_expire_server_side`, `bad_credentials_get_one_generic_answer` |
| Every admin endpoint requires a session **and** a staff account (ADR-0021) | `unauthenticated_requests_are_rejected_everywhere` (+ forged cookies), `non_staff_sessions_are_locked_out_of_the_admin_surface` |
| CSRF token on every unsafe method; Origin check; JSON-only content type | `csrf_is_required_for_every_state_changing_request`, `cross_origin_requests_are_rejected` |
| Login rate limiting per user and per IP; bounded key memory; fail-closed | `login_is_rate_limited_per_user_and_per_ip`, `huge_usernames_cannot_bloat_the_rate_limiter`, `rate_limit::tests` |
| No user enumeration | `bad_credentials_get_one_generic_answer` |
| Server-side validation; mass-assignment and unknown-field rejection | `api.rs::invalid_input_is_rejected_with_structured_errors`, `orm/tests/crud.rs` |
| Per-model permissions; 404/403 distinction; superuser-only audit log; live grant/revoke | `blog/tests/permissions.rs` |
| Audit trail of logins and writes, with no secrets | `permissions.rs::audit_log_records_who_did_what_without_secrets`, `cli.rs` |
| Lost-update protection (mandatory `If-Match`, atomic conditional write) | `blog/tests/concurrency.rs`, `orm/tests/crud.rs` |
| Bulk operations on every match: allowlisted query, at most 100 records, `If-Match` on the whole set, both grants, row policy | `security.rs::bulk_operations_on_every_match_*`, `api.rs::more_matches_than_the_bound_are_refused_not_truncated`, `concurrency.rs::a_set_that_changed_since_it_was_counted_is_left_alone`, `row_policy.rs::bulk_operations_on_every_match_never_reach_hidden_notes` |
| Audit log filters: allowlisted, bounded, malformed values refused; superusers only | `security.rs::audit_filters_refuse_unknown_repeated_and_malformed_parameters` |
| Parameterised SQL; sort/filter/search allowlists; LIKE wildcard escaping | `sql_injection_regression`, `pagination_sorting_filtering_search`, `orm/tests/crud.rs::sql_injection_attempts_are_inert` |
| Safe error responses (no SQL/table names) | `errors_do_not_leak_internals` |
| Shared login limits across instances (Redis) | `caravel-http/tests/redis_limiter.rs`, `blog/tests/redis.rs` |
| Swagger UI under CSP; relaxation confined to `/admin/api/docs/**`; API description requires a session and is per user | `blog/tests/openapi.rs`, Playwright `x-docs.spec.ts` |
| Security headers incl. CSP, nosniff, frame-ancestors none | `security_headers_on_every_response` |
| Body size and request timeout limits | `oversized_bodies_are_refused` |
| Output encoding (React text nodes; no `dangerouslySetInnerHTML`) | e2e `unsafe content is rendered as text, not HTML` |
| No path traversal in embedded asset serving | `admin/tests/assets.rs` |
| Public bind refusal | `caravel-http` unit test, `cli.rs`, `scripts/smoke.sh` |

### Two-factor login (M4-06, ADR-0021)

Optional and per account. `examples/blog/tests/totp.rs` runs on SQLite and PostgreSQL; the browser flow is `m4-totp.spec.ts`.

| Control | Test |
|---|---|
| Codes follow RFC 6238, one 30-second step early or late | `totp::tests::rfc_6238_vectors`, `one_step_of_skew_and_no_more` |
| Enabling needs the current password and one valid code; the account's other sessions end | `enrolment_needs_the_password_and_one_valid_code` |
| The state between password and code is no session; it is stored hashed, lasts five minutes, works once, and ends with a new password, deactivation, deletion or a reset | `the_state_between_the_steps_is_not_a_session`, `an_expired_foreign_or_reused_state_is_refused`, `changes_to_the_account_end_the_state_between_the_steps` |
| A code and a recovery code work once, also for concurrent requests on two instances | `a_code_works_once`, `concurrent_replays_have_one_winner_across_instances`, `the_write_decides_who_uses_a_step_not_an_earlier_read` |
| Wrong codes are limited per account and per address; a new login does not refill the budget; Redis shares it | `restarting_the_login_does_not_refill_the_budget_for_codes`, `the_budget_for_codes_is_shared_through_redis` |
| Nothing differs for enrolled accounts until the password is right | `login_takes_two_steps_only_for_enrolled_accounts` |
| Password changes and resets keep it | `a_new_password_neither_removes_nor_bypasses_the_second_factor` |
| Disabling needs the password **and** a code; a superuser can reset other accounts, not their own | `disabling_needs_the_password_and_a_code`, `only_another_superuser_resets_a_second_factor` |
| Secrets, codes and challenges stay out of logs, `Debug` output and the audit log | `totp_logging.rs`, `totp::tests` |

Disabling asks for a code as well because the password alone is weaker than it looks: a superuser's session can set that
account's password without knowing it. Whoever has neither device nor recovery codes needs a superuser, or `resettotp` on the
[command line](cli.md).

What it does not do:

* **The TOTP secrets are stored in plaintext.** The server needs them to check codes, and the framework does not manage keys.
  Whoever can read the database, or a backup of it, can compute the codes. Recovery codes and login challenges are hashed.
* **Bearer tokens are not affected.** A token acts as its owner without a code, before and after two-factor login is enabled.
  Revoke tokens you no longer trust.
* It cannot be required: there is no setting that forces accounts to enable it, and a superuser can remove it from any other
  account. Accounts without `is_staff` cannot enable it, because the settings are part of `/admin/`.
* Codes can be phished, like passwords. Passkeys (WebAuthn) are not supported.
* Someone who knows the password can use up the account's budget for codes and so keep the owner from signing in for the
  window (15 minutes by default). At the default limits they can also try 480 codes a day, each with a chance of about 3 in a
  million. Every wrong code is in the audit log as `totp_failed`: treat a series of them as a stolen password.
* The server's clock must be right. If it is off by more than 30 seconds, codes are refused.

### HTML pages and forms (ADR-0024)

| Control | Test |
|---|---|
| Escaping on by default in text and attributes; titles, contents, comments, re-displayed input and messages of the blog shown as text | `web.rs::values_are_escaped_in_text_and_attributes`, `pages.rs::hostile_text_is_shown_as_text_everywhere`, `security.rs::hostile_comment_forms_are_refused_and_nothing_is_stored` |
| Failed renders: generic 500; the log has template, line and kind, no value and no token | `logging.rs`, `pages.rs::a_template_that_fails_to_render_is_a_generic_500` |
| Form CSRF through the same `Authenticator` as the admin and REST; the token is taken from the body, never the URL | `pages.rs::the_csrf_token_of_the_own_session_is_required`, `web.rs::csrf_token_missing_wrong_foreign_or_in_the_query_is_403` |
| Anonymous forms: refused when `Origin` or `Sec-Fetch-Site` names another site | `caravel-http` unit tests, `pages.rs::anonymous_forms_are_accepted_from_this_or_a_trusted_site_only`, Playwright `public.spec.ts` |
| A page belongs to one caller (`no-store`); no token for anonymous or bearer callers; `Principal`'s `Debug` omits it | `web.rs::each_caller_gets_their_own_token_and_anonymous_callers_none`, `pages.rs::bearer_callers_need_no_csrf_token_and_are_never_shown_one` |
| Field allowlist, duplicates, NUL, invalid UTF-8, field count, body size, content type; secret fields are not sent back | `web.rs::other_methods_types_and_malformed_or_oversized_bodies_are_refused`, `mistakes_come_back_with_messages_and_escaped_values_but_never_a_secret` |
| Redirects after a form stay on the site | `page.rs::redirects_stay_on_this_site` |
| Security headers on every page and error, 408 and 413 of the base layers included | `pages.rs::malformed_requests_get_an_error_page_with_all_headers` (408: by layer order, not tested) |
| Templates come from the binary; reading them from disk is opt-in, by known name, and absent from release builds | `web.rs::reloading_reads_known_templates_only`, `a_release_build_cannot_read_templates_from_disk` (needs `--release`) |

### Accounts on public pages (ADR-0029)

`examples/blog/tests/accounts.rs` runs on SQLite and PostgreSQL; the browser flow is `x-accounts.spec.ts`.

| Control | Test |
|---|---|
| Unknown, inactive and wrong get one answer; the pages and the admin share one budget of attempts | `unknown_inactive_and_wrong_answers_are_the_same`, `the_pages_and_the_admin_share_one_budget` |
| No other site can send any of the forms, sign-out included, although the cookie is `SameSite=Lax` | `another_site_cannot_post_any_of_the_forms` |
| `next` never leads to another site | `sign_in_never_leads_to_another_site` |
| Two-factor login asks for its code here too, and after a password reset | `two_factor_login_needs_its_code_here_too`, `a_link_does_not_bypass_two_factor_login` |
| Asking for a link does not tell who has an account; the limits count unknown addresses too | `asking_for_a_link_does_not_tell_who_has_an_account`, `a_mailbox_cannot_be_flooded_and_the_limit_tells_nothing` |
| Links use the configured address and not the `Host` header, work once, and end with a new password or address | `a_mailed_link_sets_a_new_password_once`, `a_strangers_request_does_not_disable_a_link_but_a_new_password_does`, `two_links_used_together_have_one_winner`, `links_need_an_unambiguous_and_encrypted_base` |
| Changing the own address needs the password and `If-Match`, and is audited | `the_own_address_needs_the_password_and_the_current_version` |
| Passwords, tokens and addresses stay out of the log | `accounts_logging.rs` |

`SameSite=Lax` means the cookie arrives with a link from another site. Nothing may therefore change on a `GET`; keep it that way in your
own routes. Addresses are **not verified**: a wrong one lets a stranger take over the account, so check it before you set it.

### REST API controls (ADR-0015)

| Control | Test |
|---|---|
| Same sessions, CSRF and `Origin` rules as the admin on every unsafe REST request; cookie-only and wrong-token writes are 403 | `rest.rs::authentication_and_csrf` |
| Deny by default: a resource's default policy is the admin's per-model grants; each verb needs its own grant; revocation is immediate | `grants_are_the_admins_grants`, `viewset.rs::authentication_and_authorization_matrix` |
| Policy runs before the body is read; scoping before filtering/counting; out-of-scope is 404 | `query_scoping_applies_before_counting_and_pagination`, `anonymous_callers_see_only_published_posts` |
| Object-level permission on single objects and actions | `object_level_permission_blocks_writes_but_not_reads`, `custom_actions_share_the_crud_pipeline` |
| Mass assignment refused (unknown/read-only/NUL fields → 422), fail-closed when the writable set is unknown | `mass_assignment_is_refused_not_ignored`, `publishing_is_only_possible_through_the_action` |
| Lost-update protection on REST writes (`If-Match`, conditional SQL) shared with the admin's ETags | `conditional_writes`, `crud_lifecycle_persists_to_the_database_the_admin_uses` |
| Allowlisted filters/ordering/search, bound parameters, LIKE escaping, capped page size, overflow-safe offsets | `listing.rs` (`sql_injection_attempts_are_inert`, `invalid_filters_are_rejected_with_400`, `pagination_boundaries`) |
| Problem Details without internals (SQL, tables, parser positions) | `internal_errors_do_not_leak`, `hostile_input` |
| The OpenAPI document is closed to anonymous callers by default; docs can be disabled; inline styles only under the docs path; the page loads nothing external | `docs_access_policies`, `docs_can_be_disabled`, `swagger_ui_is_embedded_and_needs_no_network`, `x-rest-docs.spec.ts` |
| REST and admin model CRUD roll back when audit insertion fails; no password data in entries | `failed_audit_insert_rolls_back_admin_and_rest_mutations`, `writes_appear_in_the_admin_audit_log` |
| Account management requires superuser; changes use `If-Match` and audit in the same transaction | `accounts_are_private_conditional_and_audited`, `failed_audit_insert_rolls_back_account_creation` |
| Password change requires the old password; superuser resets and password changes invalidate other sessions | `password_changes_require_current_password_and_a_version`, `m2-accounts.spec.ts` |
| Reset tokens are hashed at rest, expire after one hour, are single-use (atomic claim), supersede prior tokens; invalid, expired, used and forged tokens all get one generic 400 — no account-existence oracle; issuance and exchange are rate-limited per client address; a rejected new password does not consume the token | `examples/blog/tests/resets.rs` on SQLite + PostgreSQL |

**REST limitations:** the session cookie must be widened from `/admin` for browser use (the cookie then reaches every route; CSRF is
enforced by the authenticator, not by path); bearer / API tokens exist (M4-04) but OAuth does not; CORS and per-route rate limits are opt-in; function-based views must enforce their own access
checks; policies, scoping and DTO field lists are only as good as the application's tests. Custom actions that write SQL directly must
manage their own audit transaction. See [rest-security.md](rest-security.md) and [known-issues.md](known-issues.md).

## Known limitations and risks

1. **No TLS in-process.** See above; `--behind-tls-proxy` is trust-based. Proxy must set/forward `Host` correctly
   or list the public origin with `--trusted-origin`.
2. **Rate limiter is per-process unless Redis is configured.** Without `--redis-url` it resets on restart and is not shared
   between instances. With Redis it is shared (ADR-0012), but Redis traffic is plaintext (no `rediss://`), a Redis outage degrades
   to the per-process limiter, and anyone who can write to your Redis can reset the limits: keep it private and password-protected. Behind a proxy the
   peer address is the proxy's, so the per-IP limit degrades to a global one (forwarded headers are deliberately not
   trusted). The per-user limit also allows an attacker to lock a known username out for 15 minutes (a DoS trade-off).
3. **Coarse permission model.** Four actions per model, per user; groups bundle those grants (ADR-0020, managed by CLI and the superuser admin API)
   and row-level rules are application-supplied (`RowPolicy`, enforced at the adapter boundary — hidden rows are 404,
   never 412), but there are no field-level rules and no time-limited grants. Superusers manage accounts in the admin
   UI; the CLI also supports grants and groups. Password change/reset and optional two-factor login exist.
   A user with `change` but not `view` can still modify records they cannot list. Superuser is all-or-nothing.
   **Audit log:** model CRUD and account changes are transactional; login/logout, CLI grants and custom SQL actions remain
   best-effort. The log is *not* tamper-proof: anyone with database write access can alter it, denied attempts are not logged, and retention is opt-in (`worker
   --audit-retention-days N` prunes old entries; deletion and its `audit_pruned` note are one transaction).
4. **Password policy is length-only** (no breach checks, no complexity rules). Argon2 parameters are the library
   defaults, not tuned for the deployment hardware.
5. **Sessions:** no concurrent-session limits, no "log out everywhere"; expired rows are purged opportunistically at
   login only. CSRF/session tokens live in JS memory/HttpOnly cookie respectively; an XSS bug would still be serious.
   Session tokens are stored hashed (SHA-256); the paired CSRF token is stored in plaintext in `admin_sessions` —
   deliberately, not an oversight (M6-02 audit): a CSRF token is not a bearer credential (it authenticates nothing
   without the HttpOnly session cookie, which the database never holds), so hashing it at rest adds nothing against
   the only relevant threat (database read access) while breaking the `current_session` bootstrap the UI relies on
   for new tabs.
6. **CSP** allows `'self'` only, and the UI has no inline scripts; styles come from the built CSS file. The one exception is
   the Swagger UI subtree (`/admin/api/docs/**`), which allows inline *styles* (never scripts). Any future inline
   script/style elsewhere needs an explicit policy change.
7. **SQLite specifics:** `LIKE` is case-insensitive for ASCII only; the database file's permissions are the
   operator's responsibility; no encryption at rest.
8. **Supply chain:** frontend dependencies are fetched from npm (and shadcn's registry, see ADR-0002). `npm audit`
   and `cargo audit` run in CI; the docs site's accepted moderate advisory IDs have an explicit allowlist.
9. **Constant-time:** `verify_password` early-returns for oversized passwords, and the unknown-user path hashes a
   dummy; residual timing differences were not measured.
10. Not reviewed: behaviour under HTTP/2, slow-loris style attacks beyond the 30 s request timeout, and large-scale
    DoS.

Report vulnerabilities privately as described in [SECURITY.md](../SECURITY.md).
