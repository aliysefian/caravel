# ADR-0016: Macro strategy for REST: a spike, and no new macros

**Status:** Accepted

## Question
Can a derive or attribute macro generate a `ModelViewSet` and its OpenAPI documentation automatically (like DRF's
`ModelSerializer` + `ModelViewSet`), safely composed with `utoipa`'s derives and Axum routing?

## Spike
What was tried, in the order it was tried:

1. **Compose existing derives.** `#[derive(utoipa::ToSchema)]` on DTOs already gives schemas for request and response bodies,
   including `read_only`, `max_length`, `deny_unknown_fields` (→ `additionalProperties: false`) and `value_type` overrides.
   `#[utoipa::path]` + `routes!` documents hand-written handlers. Both compose with Axum: that is the function-based-view
   path, and it needed no new code beyond `RestRouter::routes`.
2. **Generic handlers.** Tried: `#[utoipa::path(get, path = "/things", responses((status = 200, body = R::Response)))] async fn list<R: Resource>()`
   registered with `routes!(list::<Post>)`. `utoipa_axum::routes!` rejects the turbofish path (`no rules expected …`, utoipa-axum 0.3.0), and, on its own,
   the attribute's `body = R::Response` fails with `E0433: cannot find type R in this scope` (the macro emits a separate item that does not
   carry the function's generics). The path, schema types and operation ids depend on `R`, so ViewSet operations are built by ordinary functions from `R`'s associated types
   (`ToSchema::schemas`) and registered through the same `UtoipaMethodRouter` tuple. This works, is ordinary Rust, and is
   covered by the route-to-OpenAPI consistency tests.
3. **A `#[derive(RestResource)]` over the model** that would emit the `Create`/`Update`/`Patch`/`Response` DTOs and mappings.
   *Analysed on paper against the blog's `Post` and the test `Note`; not prototyped:*
   * it must decide *which fields are writable*. The model has no notion of "publishing must go through an action" or "owner
     is set by the server"; only the developer does. The blog's `published` field and the test model's `owner`/`locked` are
     exactly the fields a naive derive would expose (the classic mass-assignment hole);
   * validation rules (`not_blank`, cross-field rules) and PATCH nullability would need a mini-DSL in attributes, duplicating
     `Validate` and the DTO's `#[schema(...)]`;
   * the mapping boilerplate it would remove is small: in the blog, `impl ModelResource for PostResource` is 54 lines, of which the four mapping
     functions (`to_response`, `create`, `update`, `patch`) are about 25; the remainder is the associated types, the access policy and the
     query scope, i.e. exactly the security-relevant choices a macro would have to hide or take as attributes.

## Decision
No new procedural macros. The typed API (`ModelResource`, `ViewSet`, `ActionRoute`) is the supported way, and the generated
`caravel startapp` scaffold writes the boilerplate once, visibly, into the application. Consequently there are no new compile-pass
or compile-fail macro tests (the rule in `AGENTS.md` applies to *macro* changes; there are none).

## Revisit when
Two or more real resources share enough *intent* (not just shape) that a declarative attribute would be shorter *and* the
generated code could be shown to refuse mass assignment by default (an allowlist the developer must write, never a denylist).
Until then the limitation is documented: DTOs and mappings are written by hand.
