# ADR-0004: Explicit registry with type-erased adapters

**Status:** Accepted

## Decision
`AdminSite::register(SeaAdapter::<post::Model>::new(db))` — the application lists the models it exposes.
`AdminSite` stores `Vec<Arc<dyn ModelAdapter>>`; registration order is navigation order; duplicate slugs are an
error. Typed operations stay inside `SeaAdapter<M>`; only `serde_json` maps cross the trait boundary.

* **No `inventory` / `linkme`:** no technical requirement justified link-time collection. Explicit registration
  keeps the exposed surface reviewable in one place, and `register` is where a model first becomes reachable.
* **No global mutable registry:** the site is a value, so tests build independent sites.
* **Not exposed automatically:** deriving `AdminModel` alone exposes nothing. Verified by
  `model_discovery_and_metadata` (unregistered slugs, including `admin_users`, return 404).

## Consequences
Registering takes one line per model. `register` accepts any `ModelAdapter`, so non-SeaORM backends or hand-written
adapters are possible without touching the admin.
