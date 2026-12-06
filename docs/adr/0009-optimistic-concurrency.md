# ADR-0009: Optimistic concurrency with ETag / If-Match

**Status:** Accepted

## Problem
Two administrators open the same record; the second save silently overwrites the first ("lost update").

## Decision
* **Validator:** a record's ETag is the SHA-256 (first 128 bits, hex) of its JSON form (`caravel_core::etag`). It needs
  no schema change (no version column), works for every model, and changes whenever any field changes. It is sent
  as a strong, quoted `ETag` header on `GET`, `POST` (create) and on successful updates.
* **Mandatory precondition:** `PUT`, `PATCH` and `DELETE` require `If-Match: "<etag>"`.
  Missing → **428**; malformed (`*`, lists, non-hex, unquoted) → **400**; stale → **412** `precondition_failed`,
  nothing written. A record that doesn't exist is 404 whatever the tag; authorization failures take precedence.
* **Atomic, not check-then-act:** `ModelAdapter::update/delete` take `expected_etag: Option<&str>`. `SeaAdapter` reads the
  row, compares the ETag, and then issues the write as `UPDATE … WHERE pk = ? AND <every column equals the value read>`
  (`DELETE` likewise). If another writer got in between, zero rows match and the result is `Conflict` (or `NotFound` if the
  row is gone). Correctness therefore rests on one SQL statement, not on a lock in the application. `None` means an
  unconditional write for library users; the HTTP API never passes `None`.
* **UI:** the edit and delete dialogs *re-read the record when they open* (never trusting the table row), keep its ETag,
  and send it back. On 412 the dialog explains what happened, keeps the user's input visible, and offers
  **Load latest version**, which refetches and rebuilds the form from the current data.

## Evidence
`orm/tests/crud.rs::racing_writers_with_the_same_etag_cannot_both_win` (8 concurrent writers × 20 rounds → exactly one
winner), `blog/tests/concurrency.rs` (HTTP-level: 428/400/412 matrix, stale writes leave data untouched, 6 concurrent
PATCHes with one ETag → 1×200 + 5×412), Playwright `x-conflicts.spec.ts` (two real browser sessions, edit and delete).

## Limitations
* Last-write-wins still applies to *unconditional* library calls.
* The ETag covers the model's fields only; changes to columns the model doesn't declare are invisible to it.
* Comparing every column in `WHERE` is fine for small rows; very wide/large-text rows make updates heavier (unmeasured).
* No `If-None-Match`/304 caching on reads.
