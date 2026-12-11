# ADR-0018: Transactional audit for managed writes

**Status:** Accepted

## Context

An audit entry written after a successful model change could fail or be lost between statements.
The admin's type-erased `ModelAdapter` previously held its own database handle, while REST only
received the `caravel_http::AuditSink` trait. Neither interface could join a caller-owned transaction.

## Decision

* The admin begins a SeaORM transaction and calls the adapter's `create_in`, `update_in` or
  `delete_in` method. The same transaction inserts the audit entry before commit. The adapter's
  existing methods remain available for library callers that manage their own audit policy.
* REST ViewSet CRUD and detail actions calling `ActionCall::save` begin a transaction and use
  `AuditSink::record_in_transaction`. A sink without transactional support returns an error by
  default, so an authenticated write rolls back rather than silently losing its audit row.
* Account creation, grant replacement, activation and password changes likewise record audit
  in the same transaction. Password changes also revoke other sessions in that transaction.
* A database insert error is logged server-side; clients receive a generic 500. Failure injection
  tests on SQLite and PostgreSQL assert that the original model and account state survives.

The type-erased `ModelAdapter` lives in `caravel-core`, so its transaction methods reference the
SeaORM `DatabaseTransaction` type. This ties that interface to the selected persistence backend;
it adds no new Caravel crate or dependency on `caravel-admin` or `caravel-rest`. The transaction
stays caller-owned, avoiding a hidden global registry or a second database connection.

## Limits

Login/logout, CLI commands and custom actions writing arbitrary SQL are not managed model
mutations, and still need their own transaction policy. Function-based views are application
handlers and must enforce their own permission and audit rules. An unauthenticated write that an
application explicitly permits has no actor and does not add an audit row. The audit table is not
tamper-proof against database administrators.
