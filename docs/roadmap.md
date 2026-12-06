# Implementation roadmap

Only the **vertical slice** is implemented. Everything below is *proposed* and needs approval before work starts
(the brief forbids expanding scope unprompted).

## Done since the first slice
Metadata↔schema consistency check (`check_schema`), per-model permissions, audit log, optimistic concurrency
(ADR-0009, ADR-0010).

## Next (hardening)

1. Profile the Rust/SQLite request path (see known issues) and run `bench/run.sh` properly on quiet hardware; publish
   raw results with the environment file.
2. `cargo audit`/`npm audit` in CI; run the workflow on GitHub and fix what differs.
3. User and permission management in the UI, password change/reset, MFA; make audit writes transactional with the change;
   audit retention and export.
4. Dirty-form guard and deep links to records in the UI; an optional field-level merge helper after conflicts.
5. Remove Vite scaffold leftovers; decide packaging (embed `dist` in published crates).

## Then

6. More field types (dates, decimals, enums, foreign keys with selects), unique/custom validators.
7. `makemigrations` and schema diffing (explicitly deferred; must stay non-destructive and reviewable).
8. PostgreSQL support, shared session/rate-limit stores for multi-instance deployments.
9. Publish to crates.io, define MSRV, security contact and release process.

## Later / maybe

Application-level forms and templates, background tasks, plugin points — only if the slice proves the model.
