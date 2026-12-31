# REST framework developer guide

`caravel-rest` is Caravel's native REST layer: typed request/response DTOs, function-based views, generic views, a
`ModelViewSet`-style resource, a router that creates HTTP routes **and** OpenAPI operations from one registration, page-number
pagination with allowlisted filtering/ordering/search, Problem Details errors, and an embedded Swagger UI. It reuses the admin's
accounts, sessions, per-model grants, model metadata and audit log without depending on `caravel-admin`
([ADR-0015](adr/0015-native-rest-framework.md)).

Everything in this page is **implemented and tested** unless it sits under "Not implemented / proposed" at the end.
Related: [rest-security.md](rest-security.md) · [rest-openapi.md](rest-openapi.md) · [rest-errors.md](rest-errors.md).

**New here?** Follow [Build a REST API: a worked example](rest-tutorial.md) first.

## Quick start

```bash
caravel new shop && cd shop
caravel startapp tickets          # writes src/tickets/{models,migration,serializers,permissions,services,views,urls,admin}.rs
# replace the four `// startapp:` marker comments with the lines startapp printed, then:
caravel migrate
caravel createsuperuser --username admin
caravel runserver                 # REST at /api/v1/tickets, docs at /docs (sign in at /admin/ first)
caravel openapi export -o openapi.json   # no database needed
```
The complete worked example is `examples/blog` (`src/rest/`): a `Post` API with a custom `publish` action, public reads of
published posts, grant-protected writes, and a function-based view in a nested router.

## The pieces

```rust
let api = RestRouter::new()                                  // collects endpoints; nothing is validated yet
    .viewset(ViewSet::new(PostResource, db.clone())          // six CRUD operations …
        .action(publish_action()))                           // … plus a custom action
    .nest("/blog", RestRouter::new().routes(routes!(summary)))   // function-based view under /blog
    .build(&RestConfig::default(), Arc::new(site.authenticator()), Arc::new(site.audit_sink()))?; // validate + mount + document
let app = site.router().merge(api.router);                   // api.openapi is the document
```
`build` returns `Err(Vec<BuildError>)` for route conflicts, duplicate operation ids, a bad prefix/version, or a resource that
cannot be documented; the application should treat that as a startup failure.

`RestConfig`: `title`, `description`, `prefix` (default `/api`; required), `version` (URL segment, default `v1`; `None` for
none), `api_version` (`info.version`), `trailing_slash` (`Never` default / `Always`; the other form is a 404 Problem),
`docs` (see [rest-openapi.md](rest-openapi.md)), `cors_origins`, `rate_limits`, `session_cookie_name` and
`csrf_header` (documentation only).
`RestRouter::nest("/x", other)` re-roots another router's endpoints; `merge(other)` combines routers at the same level.
Routers outside the API prefix (the admin, your own routes) keep their own 404 behaviour: the Problem fallbacks live inside the prefix.

### `HEAD`, `OPTIONS` and `Accept`

These are answered for every registered route, function-based views included, from the same registration that produces the
OpenAPI document:

* `HEAD` runs the `GET` handler (same permissions, scoping, headers and `ETag`) and sends no body. It spends the `GET`
  rate-limit budget.
* `OPTIONS` answers 204 with `Allow`. It needs no credentials and runs no query, so it describes the route, never whether an
  object exists. Preflights from configured CORS origins are still answered by the CORS layer. A 405 carries the same `Allow`.
* `Accept` is checked against the media types the operation documents for success. If none is acceptable the answer is a
  406 Problem, sent **before** the handler runs, so a refused write changes nothing. No header, an empty one and `*/*` accept
  everything; the most specific range wins (`application/json;q=0, */*` refuses JSON); parameters other than `q` are ignored.
  Operations without a success body (204) are not negotiated, and errors are always `application/problem+json`.

ViewSets and actions produce JSON only. A function-based view that returns something else must say so
(`content_type = "text/csv"` in `#[utoipa::path]`), because that declaration is what `Accept` is compared with.

### Browser origins and request budgets

Both controls are opt-in. Supply full origins (scheme, host, optional port), not a wildcard, in
`RestConfig::cors_origins`. Only those origins receive CORS response headers; preflights allow the
registered HTTP methods plus `Content-Type`, `If-Match` and `X-CSRF-Token`. Credentials remain
subject to the authenticator's CSRF/Origin checks. The admin session cookie uses `SameSite=Lax`, which browsers
do not send with another site's scripts, so cross-site cookie authentication is not enabled by this CORS setting.

```rust
use std::{sync::Arc, time::Duration};
use axum::http::Method;
use caravel_http::RateLimiter;
use caravel_rest::{RestConfig, RouteLimit};

let config = RestConfig {
    cors_origins: vec!["https://client.example".into()],
    rate_limits: vec![RouteLimit {
        method: Method::GET,
        path: "/posts".into(), // relative to /api/v1
        limiter: Arc::new(RateLimiter::new(120, Duration::from_secs(60))),
    }],
    ..Default::default()
};
```

For multiple servers, provide `caravel_http::RedisRateLimiter::new(redis_url, prefix, 120,
Duration::from_secs(60))` instead; it shares the budget through Redis and falls back to a
per-process budget during outages. Keys use the registered method, path and direct peer IP, never
client-supplied forwarding headers. Behind a reverse proxy the peer is the proxy and the limit
becomes shared across its clients; apply a client-IP budget at the trusted proxy if needed. A
rejected request returns `429` Problem Details and `Retry-After` seconds. Limits must name a
registered operation or the router fails to build.

## DTOs and validation

Requests and responses are your own types; **models are never serialized to clients**.

```rust
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PostCreate {
    #[schema(max_length = 200)]
    pub title: String,
    pub content: String,
}
impl Validate for PostCreate {
    fn validate(&self, e: &mut ValidationErrors) {
        check::not_blank(e, "title", &self.title);
        check::max_chars(e, "title", &self.title, 200);
    }
}
```
* Separate `Create`, `Update` (PUT, full replacement), `Patch` and `Response` types; each gets its own OpenAPI schema.
* `Validate` runs after deserialization and fills the same `ValidationErrors` the admin uses (`{field: [messages]}`,
  `__all__` for non-field). Helpers in `validate::check`: `not_blank`, `max_chars`, `min_chars`, `range`.
* **Writable fields come from the schema.** A body key that is not a property of the DTO's schema, or is `#[schema(read_only)]`,
  is refused with `422 {"errors": {"<key>": ["Unknown or read-only field."]}}` (mass-assignment protection that does not rely on
  remembering `deny_unknown_fields`, though you should still add it). NUL characters anywhere in a body are refused (422).
  A missing required field is reported against that field. Serde's parser messages are never echoed.
  If the writable set cannot be derived (a DTO with `#[serde(flatten)]` or an enum schema), requests fail closed with a 500 and a log line.
* **PATCH semantics:** declare fields as `Patch<T>` with `#[serde(default)]` and `#[schema(value_type = Option<T>)]`.
  `Patch::Missing` (absent), `Patch::Null` (explicit `null`), `Patch::Value(v)`. A `null` for a non-nullable column must be
  rejected in `Validate` (see the blog's `PostPatch`); for a nullable column apply `Null` as `NULL`.

## Function-based views

Plain async Axum handlers. `Caller` runs the shared authenticator (including CSRF/`Origin` for unsafe methods) and yields
`Option<Principal>`; `Body<T>` is the validated JSON body.

```rust
#[utoipa::path(get, path = "/summary", operation_id = "blog_summary", tag = "blog",
    responses((status = 200, body = BlogSummary),
              (status = 401, body = caravel_rest::Problem, content_type = "application/problem+json")),
    security(("sessionCookie" = [])))]
pub async fn summary(State(db): State<DatabaseConnection>, caller: Caller) -> Result<Json<BlogSummary>, RestError> {
    caller.require_authenticated()?;
    …
}
// registration (note the `__path_summary` import that `routes!` needs):
RestRouter::<DatabaseConnection>::new().routes(routes!(summary))
```
The handler *must* check access itself (`caller.require_authenticated()` or `caller.require(&policy, "resource", Operation::…)`); nothing is
enforced for you beyond authentication and CSRF. The operation id must be unique across the API (utoipa defaults to the function name).
`#[utoipa::path]` security names are `sessionCookie` and `csrfToken` (`bearerToken` is added for you). Router state: `RestRouter<S>`; apply the state to the built
`api.router` with `.with_state(...)` before merging.

## Resources, ViewSets and generic views

A resource is a type implementing `ModelResource` (add `#[caravel_rest::async_trait]` if you override an async hook):

| Item | Required? | Meaning |
|---|---|---|
| `type Model`, `type Active` | yes | The SeaORM model (it must derive `AdminModel`) and its `ActiveModel` |
| `type Pk` | yes | URL id type (`i32`, `i64`, …); an id that does not parse is a 404 |
| `type Create / Update / Patch / Response` | yes | The four DTOs |
| `to_response`, `create`, `update`, `patch` | yes | Explicit mappings. Set only what clients may control |
| `permission(op)` | no | Default `ModelPermissions` (the admin's grants). See [rest-security.md](rest-security.md) |
| `scope(caller, select)` | no | Query scoping, applied before filter/count/pagination and to every lookup |
| `object_permission(caller, op, model)` | no | Object-level check on one object (false → 403) |
| `query_spec()` | no | Filter/order/search allowlists (default: the model metadata's flags, equality filters only) |
| `pagination()` | no | Default `PageNumberPagination` (25, max 100); limit/offset and primary-key cursor strategies are also provided |
| `include_spec()` | no | Allowlisted related response fields accepted by `?include=`; closed by default |
| `serialize_many(ctx, models, include)` | no | Batch response mapping for related expansion; called once for a list page or retrieve |
| `before_create`, `before_update`, `before_destroy` | no | Async business-logic hooks (set the owner, enforce rules) |

`ViewSet::new(resource, db)` exposes all six standard operations (a `ModelViewSet`) plus collection bulk update/delete
when partial update/destroy are enabled; `.operations(Operations::LIST | Operations::RETRIEVE)`
restricts them; `.if_match(IfMatch::Optional)` relaxes the precondition requirement; `.action(route)` adds a custom action.
The generic views are the same thing with a fixed operation set:

| Type | Operations |
|---|---|
| `ListApiView` | `GET /{r}` |
| `CreateApiView` | `POST /{r}` |
| `RetrieveApiView` | `GET /{r}/{id}` |
| `UpdateApiView` | `PUT`, `PATCH /{r}/{id}` |
| `DestroyApiView` | `DELETE /{r}/{id}` |
| `ListCreateApiView` | `GET`, `POST /{r}` |
| `RetrieveUpdateDestroyApiView` | `GET`, `PUT`, `PATCH`, `DELETE /{r}/{id}` |

(`ListApiView::viewset(resource, db)` returns a `ViewSet`; two views on the same operation conflict at `build`.) `{r}` is the model's
admin slug. Operation ids: `{slug}_list|create|retrieve|update|partial_update|destroy`, `{slug}_{action}`.

Behaviour of the standard operations (all tested):

| Operation | Success | Notes |
|---|---|---|
| list | 200 page envelope | scope → filter/search → count → order → page; `page_size` ≤ max |
| retrieve | 200 + `ETag` | out of scope or bad id → 404 |
| create | 201 + `Location` (relative) + `ETag` | audited (`create`) |
| update / patch | 200 + new `ETag` | needs `If-Match` (428/412), conditional in SQL, audited (`update`, with a field diff); an empty PATCH writes nothing |
| destroy | 204 | needs `If-Match`; audited (`delete`); a foreign-key block is a 409 |
| bulk patch | `200 {updated,results}` | `PATCH /{r}/bulk`; 1–100 `{id,etag}` items plus one normal Patch DTO; scope, object permission, hooks, validation and audit per row; atomic |
| bulk delete | `200 {deleted}` | `DELETE /{r}/bulk`; 1–100 `{id,etag}` items; destroy hook and audit per row; atomic |

Unique/foreign-key violations caused by the client are 409 Problems; every other database failure is an opaque 500.
Bulk IDs must be unique and each ETag is the quoted strong validator from an unexpanded object response. A stale ETag,
out-of-scope object, object-permission denial, validation error, constraint failure or audit failure rolls back every row.

```json title="PATCH /api/v1/posts/bulk"
{
  "items": [
    { "id": 17, "etag": "\"8a7b3b09f1290e11b7ed2f65ecb4ba21\"" },
    { "id": 23, "etag": "\"745346e345a8682067e8f74d83c10c4b\"" }
  ],
  "changes": { "published": true }
}
```

`changes` is deserialized as the resource's existing `Patch` DTO, so the bulk route does not create a second writable-field
surface. Strong per-row ETags are mandatory for bulk mutations even when the ViewSet relaxes single-record writes with
`IfMatch::Optional`. The response preserves input order. No-op rows appear in `results` but do not increment `updated` or
produce an audit row.

## Related objects

Related reads are explicit and opt-in. Name each expandable response field, then override `serialize_many` to fetch all
needed rows in one query and preserve the input order. The hook receives `Ctx`, so the related query must apply the target's
authorization scope itself; Caravel does not auto-expose a registered model or guess cross-resource policy.

```rust
fn include_spec(&self) -> IncludeSpec {
    IncludeSpec::allow(&["topic"])
}

async fn serialize_many(
    &self,
    ctx: &Ctx<'_>,
    articles: &[article::Model],
    include: &IncludeSet,
) -> Result<Vec<ArticleResponse>, RestError> {
    let mut out: Vec<_> = articles.iter().map(ArticleResponse::from).collect();
    if !include.contains("topic") {
        return Ok(out);
    }

    let ids: BTreeSet<_> = articles.iter().map(|article| article.topic_id).collect();
    let topics = topic::Entity::find()
        .filter(topic::Column::Id.is_in(ids))
        .filter(topic::Column::Owner.eq(ctx.caller.require_authenticated()?.username.clone()))
        .all(ctx.db)
        .await
        .map_err(RestError::internal)?;
    // Index by id, then assign each nested `topic` without changing article order.
    attach_topics(&mut out, articles, topics);
    Ok(out)
}
```

Clients request `GET /api/v1/articles?include=topic`. Names are comma-separated, bounded, documented in OpenAPI and
rejected when unknown, duplicated or malformed. Pagination links preserve `include`. The hook runs once per page, so a
batch query avoids N+1 behavior. Expanded retrieve responses use a weak ETag covering both the model and serialized nested
data; use it for `If-None-Match`, and fetch the unexpanded object when a later write needs a strong `If-Match` value.

Writes remain separate and explicit: add `topic_id: Option<i32>` to the Create/Update/Patch DTO only when clients may set it,
and validate that the caller may select that target in `before_create` / `before_update`. A nested `topic: {...}` key is not
in the writable DTO schema and is rejected with 422. Nested writes and automatic relation discovery are deliberately absent.

## Custom actions

```rust
ActionRoute::new(
    ActionSpec::detail("publish", Method::POST, Grant::Change).summary("Publish a post"),
    |call: ActionCall<PostResource, NoInput>| async move {
        let post = call.object.as_ref().expect("detail action");
        services::check_publishable(post)?;
        let saved = call.save(|_, a| a.published = Set(true)).await?;   // conditional, audited as `action:publish`
        Ok(Reply::new(PostResponse::from(&saved)).with_etag(&saved.to_record()))
    },
)
```
`ActionSpec::detail` → `/{r}/{id}/{name}`, `::collection` → `/{r}/{name}`; methods GET/POST/PUT/PATCH/DELETE (GET is *safe*: it
may only require the `view` grant and must not change state). By the time the closure runs: authenticated, authorized
(`permission(Operation::Custom{..})`, default: the grant you named), object loaded through `scope` and `object_permission`,
`If-Match` verified (state-changing detail actions), body parsed and validated (`Input<B>`; `NoInput` for none). Outputs:
`Reply<T>` (JSON) or `NoContent`. Action names, methods and grants are validated at `build`.

## Pagination, filtering, ordering, search

`GET /api/v1/posts?page=2&page_size=25&published=true&title__contains=rust&ordering=-id,title&search=hello`

| Parameter | Rule |
|---|---|
| `page`, `page_size` | integers ≥ 1; `page_size` ≤ the resource maximum (default 100); `page` is overflow-checked; past the end → empty page |
| `field=value`, `field__op=value` | `field` must be allowlisted; ops per type: `exact` (default), `gt gte lt lte` (integers), `contains startswith` (text, case-insensitive, `%`/`_`/`\` escaped); values are typed (bad integer/boolean → 400), ≤ 200 chars |
| `ordering` | comma-separated allowlisted fields, `-` for descending, ≤ 3 distinct; the primary key is always the final tie-breaker |
| `search` | case-insensitive substring over the allowlisted text fields, ≤ 100 chars |
| `include` | comma-separated names from the resource's explicit `IncludeSpec`; unknown, duplicate or malformed names → 400 |
| anything else | 400; a parameter given twice → 400 |

Response: `{"count", "page", "page_size", "total_pages", "next", "previous", "next_page", "previous_page", "results": [...]}`.
`next`/`previous` are root-relative URLs (or `null`) that preserve filters, search, ordering and the requested page size;
`next_page`/`previous_page` are the corresponding page numbers. Past the last page, `previous` links to the last available
page. `count` excludes rows the caller may not see. Widen an allowlist **explicitly**:

```rust
fn query_spec(&self) -> QuerySpec {
    let meta = &<post::Model as AdminModel>::META;
    QuerySpec::from_meta(meta)                       // filterable/sortable/searchable flags of the model
        .allow(meta, "rank", &[FilterOp::Gt, FilterOp::Lte])   // panics at startup for a typo or a wrong type
        .order_by(&["id", "rank"])
}
```

Select another built-in strategy from the resource:

```rust
fn pagination(&self) -> Box<dyn Pagination> {
    Box::new(CursorPagination::new(25, 100))
    // Or: Box::new(LimitOffsetPagination::new(25, 100))
}
```

Limit/offset responses contain `count`, `limit`, `offset`, `next`, `previous`, and `results`. Cursor responses contain
`count`, `page_size`, `next`, `previous`, and `results`; their opaque cursor is tied to stable descending primary-key
ordering (integer or UUID), so `ordering` is rejected and omitted from OpenAPI. All links preserve allowlisted filters and
search. Never widen an allowlist without a test (`crates/caravel-rest/tests/listing.rs` shows the patterns).

## Testing your API

`examples/blog/tests/common` builds the whole router, logs in through the admin API and drives requests with `tower::ServiceExt`
against a real database (`TestDatabase`: SQLite, or PostgreSQL when `CARAVEL_TEST_DATABASE_URL` is set). Cover at least: the 401/403/404
matrix, validation and a hostile case for every new client-controlled input, `If-Match`, and (if you use `scope`) a test that an
out-of-scope row is invisible to list, count and retrieve.

## Files and images

A model with `image` or `file` fields needs a storage: `ViewSet::new(PostResource, db).media(storage)`. The ViewSet then serves
`GET`, `PUT` and `DELETE` on `/{resource}/{id}/{field}`, with the permissions, `If-Match` and audit of the other operations, and
documents the upload so that Swagger UI shows a file picker. See [media.md](media.md).

## Not implemented / proposed

* **Authentication:** the admin's session cookie, or a bearer / API token (`caravel-auth` `tokens`, M4-04; ADR-0021). OAuth is not implemented.
* Representations other than JSON for ViewSets and actions (an `Accept` that excludes JSON is a 406).
* Nested relation writes.
* **Macros:** no `#[derive]` generating resources or DTOs ([ADR-0016](adr/0016-rest-macro-feasibility-spike.md)); DTOs and mappings are written by hand, `caravel startapp` writes the first copy.
* Validation is hand-written (no Garde/Validator derive).
