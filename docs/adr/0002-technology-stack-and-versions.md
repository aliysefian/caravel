# ADR-0002: Technology stack and verified versions

**Status:** Accepted

## Context
The brief mandates a stack; versions had to be verified for compatibility rather than assumed. Checked on
2026-12-05 against crates.io / npm, then proven by building and testing together on Rust 1.100.1 (aarch64 Linux).

## Decision

| Area | Choice | Notes |
|---|---|---|
| Runtime / HTTP | tokio 1.54, axum 0.8, tower 0.5, tower-http 0.7 | `axum` default features off; only what is used |
| ORM | sea-orm 2.0.4 (+ migration), SQLite via sqlx 0.9 | classic `DeriveEntityModel` entities |
| Macros | syn **3.0**, quote 1, proc-macro2 | syn 3 default features suffice for derives; no API friction observed |
| Errors / logs / CLI | thiserror 2, tracing 0.1, clap 4.6 (`derive`, `env`) | |
| Passwords | argon2 0.6 (Argon2id, library default parameters) | PHC strings |
| Embedding | rust-embed 8.14 with `debug-embed` | see ADR-0007 |
| Frontend | React 19, TypeScript 7, Vite 8, Tailwind 4, shadcn/ui, TanStack Query 5, TanStack Table **9** | |
| Browser tests | Playwright (Chromium) | |

Observations worth recording:

* **TanStack Table 9** has a different API from v8 (`useTable({ features, … })`, `tableFeatures`, no
  `getCoreRowModel`). The UI uses the v9 API with no optional features, because sorting, filtering and pagination
  are server-side.
* **TypeScript 7** removed `baseUrl`; path aliases use `paths` only.
* **shadcn CLI 4.24** generated components importing `cn` from an npm package literally named `cn` rather than a
  local helper. That package was removed and the imports point at `@/lib/utils` (clsx + tailwind-merge). Review
  generated shadcn output before trusting it.
* `sea-orm-migration`'s `cli` feature (pulls clap and sea-orm-cli) is **not** enabled; the framework calls
  `MigratorTrait` directly.
* The workspace uses edition 2024 (needs ≥ 1.85). M2 pins an MSRV of **1.98** in the package metadata;
  `cargo +1.98 check --workspace --locked` passes, and CI runs tests on that toolchain.

## Consequences
Everything is exact-locked by `Cargo.lock` and `package-lock.json`; CI uses `--locked` and `npm ci`.
