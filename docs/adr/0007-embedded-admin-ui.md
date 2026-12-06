# ADR-0007: Embedded admin UI and release guard

**Status:** Accepted

## Decision
The React app is built by Vite into `crates/caravel-admin/frontend/dist` and embedded with `rust-embed`.

* `debug-embed` is on, so debug builds embed too: tests exercise exactly what ships, and the binary never reads
  `dist/` from disk at runtime. Consequence: after rebuilding the UI, Cargo must rebuild `caravel-admin`
  (`build.rs` emits `rerun-if-changed=frontend/dist`).
* `build.rs` **fails release builds** when `frontend/dist/index.html` is missing (override only with
  `CARAVEL_ALLOW_MISSING_ADMIN_UI=1`); debug builds warn and serve a 503 explaining what to do. This prevents
  silently shipping an admin without a UI. CI verifies the refusal and that the guard leaves no stray directory.
* Hashed `assets/*` are served `immutable`; `index.html` is `no-cache`; extension-less unknown paths fall back to
  `index.html` (client routing); unknown files 404. Lookup is by exact embedded key, so there is no filesystem
  traversal surface (covered by tests).
* The UI is metadata-driven: one `ModelPage` / `RecordDialog` renders any registered model. Routing is a tiny
  hash router (`#/posts`) — no router dependency.
* The deployed binary needs no Node.js: `scripts/smoke.sh` runs the release binary with `PATH=/usr/bin:/bin`.

## Consequences
`dist/` is not committed; fresh clones must run `npm ci && npm run build` before a release build. Packaging the
crate for crates.io would need `dist/` included in the package (not yet addressed).
