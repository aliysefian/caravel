# ADR-0027: Plugin points with explicit registration

**Status:** Proposed (2026-12-24). Gates task M6-05 in [docs/tasks.md](../tasks.md). The maintainer decided on 2026-12-31 to wait
until someone needs plugins, so this authorizes nothing.

## Context

Third parties want to extend a Caravel application: an admin page for an internal tool, a CLI subcommand for a
deployment workflow, a REST authenticator for a company SSO. The framework's ground rules forbid the usual discovery
mechanisms: **no global mutable registries, no `inventory`/`linkme`, no auto-exposed models** (AGENTS.md; ADR-0004
made exposure explicit with `AdminSite::register`). "Plugin" must therefore mean the same thing it means everywhere
else in Caravel: a trait the third party implements, wired by the application's own startup code.

Task M6-05 names three plugin points: admin pages, CLI subcommands, REST authenticators. An example plugin must
live in the repo, and the mechanism must be tested — a plugin point that only works in theory is not a feature.

## Decision (proposed)

### 1. One rule: explicit registration at wiring time

A plugin is a value the application constructs in its own `main`/`Project` wiring and hands to a registration
function. There is no static initializer, no env-var discovery, no linker magic. If the application does not wire a
plugin, the plugin does not exist in the binary — which also keeps the M6-01 API freeze meaningful: every plugin
trait is public API and follows the deprecation policy in CONTRIBUTING.md.

### 2. Admin pages: `AdminPlugin` merged under a prefix

```rust
pub trait AdminPlugin: Send + Sync {
    /// Lowercase [a-z0-9_-], 1-100 chars — the same vocabulary as model slugs.
    fn name(&self) -> &str;
    /// The routes to mount under /admin/plugins/{name}/.
    fn router(&self, ctx: &PluginContext<'_>) -> Router;
}
```

* `AdminSite::register_plugin(plugin: Box<dyn AdminPlugin>)` validates the name (rejecting duplicates and names
  that collide with a model slug or a built-in route) and merges the plugin's router **inside** `AdminSite::router()`,
  so it inherits the base layers (CORS, compression, request limits) and the identity extractors (`Authed`) — the
  AGENTS.md pitfall "routes outside `AdminSite::router()` don't get base layers" is structurally avoided, not worked
  around per-plugin.
* `PluginContext` exposes what a page needs and nothing more: the database connection, the admin config, and the
  registered model definitions. It is not a capability dump: a plugin cannot reach another plugin's state, and there
  is no plugin-to-plugin registry.
* Plugin pages are server-rendered routes (HTML or JSON) — the framework provides mounting, base layers and identity,
  not rendering. Extending the embedded React UI is explicitly **out of scope**: the SPA ships embedded and closed
  (ADR-0007); a plugin that needs new admin *screens* builds them as its own pages or waits for the UI to grow a
  real extension model (not proposed here).
* Authorization stays the application's: a plugin page that touches sensitive data checks `Authed`/grants itself,
  exactly like the framework's function-based REST views must (`Caller::require…`). The framework guarantees the
  identity is there, not that the page uses it.

### 3. CLI subcommands: `Project::cli_plugins()`

* The `Project` trait gains `fn cli_plugins() -> Vec<Box<dyn CliPlugin>>` (default: empty). `CliPlugin` is
  `{ name, about, clap command, async handler }`; `caravel_cli::run` adds the plugin subcommands to the derived
  parser **before** parsing, and dispatch matches the name. Unknown names stay clap's error — the closed
  `Command` enum is untouched, so existing CLI behaviour, tests and the M6-01 freeze are unaffected.
* The handler receives the same context the built-in commands get (database connection, config); it returns
  `Result<(), CliError>`, so plugin errors print like framework errors and exit non-zero.
* No global command registry: the list comes from the project's own wiring, same as `admin_site` and `schedules`.

### 4. REST authenticators: the seam already exists — formalise it

`caravel_http::Authenticator` (ADR-0015) is already the plugin point REST uses for identity: `RestRouter::build`
takes an `Arc<dyn Authenticator>`. This ADR makes it official without new machinery:

* The trait is documented as a stable extension point (public API; open seam per the M6-01 policy — never sealed,
  never given required methods).
* The example plugin ships one implementation (a bearer-token authenticator backed by `caravel-auth` tokens), wired
  by the example application, with tests proving a REST resource accepts the plugin's identity through the existing
  `ModelPermissions` path. No REST router changes are required.

### 5. The example plugin: `examples/plugin-demo`

A workspace-member crate (like `examples/blog`) that wires all three points — one admin page plugin, one CLI
subcommand, one REST authenticator — and is exercised by integration tests, including hostile cases (unauthorised
page access, duplicate plugin name, unknown action). It is the executable specification: if a plugin point cannot be
demonstrated there, it does not ship.

## Alternatives considered

* **`inventory`/`linkme` static registration.** Rejected by the ground rules and by experience: it makes binaries
  unpredictable (what got linked in?), defeats the M6-01 freeze, and hides wiring that must be explicit.
* **A plugin manifest discovered at runtime (files, env).** Rejected: same discovery problems, plus a new config
  surface; the application's `main` is already the composition root, and Rust's type system enforces the trait there.
* **Extending the React admin UI from plugins.** Rejected for v1: the SPA is embedded and closed (ADR-0007); a
  client-side extension protocol is a much larger design (sandboxing, asset loading, CSP) and is not needed for the
  three points M6-05 names.

## Consequences

* Three new public traits (`AdminPlugin`, `CliPlugin`, plus the formalised `Authenticator` seam) and two new methods
  (`AdminSite::register_plugin`, `Project::cli_plugins`) — all covered by the M6-01 freeze policy.
* `examples/plugin-demo` joins the workspace; CI builds and tests it with the rest (the scaffold e2e and workspace
  test runs pick it up automatically).
* The "no global registries" rule gains a concrete, tested shape: plugins exist only when the application wires
  them, and the wiring is visible in the example.
