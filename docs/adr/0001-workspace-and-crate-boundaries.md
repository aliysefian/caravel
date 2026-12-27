# ADR-0001: Native Rust workspace and crate boundaries

**Status:** Accepted. *Amended by [ADR-0013](0013-background-tasks-with-apalis.md) (a seventh crate, `caravel-tasks`, for background jobs), [ADR-0015](0015-native-rest-framework.md) (an eighth, `caravel-rest`, for the REST framework), [ADR-0021](0021-auth-crate.md) (a ninth, `caravel-auth`, for identity beyond the admin) and [ADR-0024](0024-templates-and-forms.md) (a tenth, `caravel-web`, for HTML pages and forms).*

## Context
The goal is a Django-inspired *native* Rust framework. No Python bindings, PyO3, hybrid runtimes or
Django compatibility. The initial scope allows at most six framework crates.

## Decision
One Cargo workspace, six framework crates, with dependencies pointing only downward:

```
caravel-macros   (syn/quote only; no Caravel dependency)
caravel-core     (serde, thiserror, async-trait; no Caravel dependency)
      ▲
caravel-http     → core                      (axum, tower-http)
caravel-orm      → core, macros              (sea-orm)
caravel-admin    → core, http                (+ orm as dev-dependency only)
caravel-cli      → admin, http, orm
caravel-tasks     → admin                     (apalis; added by ADR-0013; used by cli)
caravel-rest      → core, http, orm           (utoipa; added by ADR-0015; never depends on admin)
examples/blog     → everything above          (an application, not a framework crate)
```

* `core` never depends on a higher-level crate and has no HTTP or database dependency.
* `macros` emits paths under `::caravel_orm::…` but does not depend on it; the trait and derive share
  the name `AdminModel` (different namespaces) and are re-exported together from `caravel-orm`.
* `admin` registers models through the object-safe `ModelAdapter` trait from `core`, so it does not
  need the ORM at all (see ADR-0004).
* No global mutable state anywhere: the registry is a value owned by the application.

## Alternatives considered
* Fewer crates (merge `http` into `admin`): rejected; the error type, layers, rate limiter and bind policy are
  useful to application routes too (the blog uses `apply_base_layers` for its own routes).
* A separate `caravel-auth` crate: deferred; it would be a seventh crate. Auth currently lives in `admin`.

## Consequences
Compile-time and conceptual boundaries are enforced by the manifest graph. `caravel-admin` owning the auth
tables is a deliberate simplification that should be revisited if non-admin authentication is added.
