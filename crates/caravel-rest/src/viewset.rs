//! `ModelViewSet`: typed CRUD over a SeaORM model with explicit DTOs.
//!
//! You describe a resource by implementing [`ModelResource`]: the model, the four DTO types, the explicit
//! DTO↔model mappings, and (optionally) permissions, query scoping, filtering and hooks. [`ViewSet`] turns it
//! into list / retrieve / create / update (PUT) / partial update (PATCH) / destroy endpoints, plus custom
//! actions, with matching OpenAPI operations. Models are never exposed directly: only `Response` DTOs leave
//! the server and only `Create`/`Update`/`Patch` DTOs enter it.

use std::collections::BTreeSet;
use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use axum::Extension;
use axum::Json;
use axum::extract::{OriginalUri, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, delete, get, patch, post, put};
use caravel_core::{
    CountCache, FieldKind, JsonMap, MAX_BULK_ITEMS, ModelMeta, RowPolicy, caller_identity_key, count_key,
    etag,
};
use caravel_http::media::{Storage, discard, files_of};
use caravel_orm::{AdminModel, is_foreign_key_violation, unchanged, validate_candidate};
use sea_orm::{
    ActiveModelBehavior, ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DbErr,
    EntityTrait, FromQueryResult, IntoActiveModel, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
    Select, SqlErr, TransactionTrait, Value as SeaValue,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use utoipa::ToSchema;
use utoipa::openapi::HttpMethod;
use utoipa::openapi::path::Paths;
use utoipa_axum::router::UtoipaMethodRouter;

use crate::RestError;
use crate::actions::ActionRoute;
use crate::context::{
    Caller, RestServices, audit_in_transaction, if_match, parse_dto_with, quote_etag, read_json,
};
use crate::doc::{OpDoc, etag_header, if_match_param, if_none_match_param, path_param, security};
use crate::permission::{ModelPermissions, Operation, Permission};
use crate::query::{PageData, PageNumberPagination, Pagination, Params, ParsedQuery, QueryPairs, QuerySpec};
use crate::related::{IncludeSet, IncludeSpec};
use crate::router::BuildError;
use crate::schema::{Schemas, writable_fields};
use crate::validate::Validate;

pub type EntityOf<R> = <<R as ModelResource>::Model as AdminModel>::Entity;

/// Request-scoped facts handed to hooks.
pub struct Ctx<'a> {
    pub caller: &'a Caller,
    pub db: &'a DatabaseConnection,
}

/// Describes one REST resource. See the crate docs and `docs/rest-framework.md` for a full example.
#[async_trait]
pub trait ModelResource: Send + Sync + 'static {
    /// The SeaORM model. Must derive `AdminModel` (metadata is shared with the admin).
    type Model: AdminModel<Entity: EntityTrait<ActiveModel = Self::Active>>
        + FromQueryResult
        + IntoActiveModel<Self::Active>
        + Clone
        + Send
        + Sync
        + 'static;
    type Active: ActiveModelTrait<Entity = <Self::Model as AdminModel>::Entity>
        + ActiveModelBehavior
        + Send
        + 'static;
    /// Primary-key type of the URL (`/posts/{id}`). An id that does not parse is a 404.
    type Pk: FromStr + Into<SeaValue> + Send + Sync + 'static;
    /// `POST` body.
    type Create: DeserializeOwned + Validate + ToSchema + Send + 'static;
    /// `PUT` body (full replacement).
    type Update: DeserializeOwned + Validate + ToSchema + Send + 'static;
    /// `PATCH` body. Use [`crate::Patch`] fields to tell absent from `null`.
    type Patch: DeserializeOwned + Validate + ToSchema + Send + 'static;
    /// What leaves the server. Never the model itself.
    type Response: Serialize + ToSchema + Send + 'static;

    /// Explicit model → response mapping.
    fn to_response(&self, model: &Self::Model) -> Self::Response;

    /// Explicit create DTO → new row. Set only the fields you intend clients to control; anything else
    /// (ids, owners, timestamps) is yours to fill here or in [`ModelResource::before_create`].
    fn create(&self, dto: Self::Create) -> Self::Active;

    /// Apply a validated `PUT` body to the loaded row.
    fn update(&self, active: &mut Self::Active, dto: Self::Update);

    /// Apply a validated `PATCH` body: touch only the fields that are not [`crate::Patch::Missing`].
    fn patch(&self, active: &mut Self::Active, dto: Self::Patch);

    // ----- policy -----

    /// Access policy per operation. **Default: the admin's model grants** ([`ModelPermissions`]), i.e. closed
    /// to everyone who was not granted `view`/`add`/`change`/`delete` on this model (superusers pass).
    fn permission(&self, _op: Operation) -> &dyn Permission {
        &ModelPermissions
    }

    /// Query scoping: restrict which rows this caller can see at all. Runs before filtering, counting and
    /// pagination, and before every single-object lookup (out-of-scope rows are 404).
    fn scope(&self, _caller: &Caller, select: Select<EntityOf<Self>>) -> Select<EntityOf<Self>> {
        select
    }

    /// Object-level permission for retrieve/update/patch/destroy/actions on an in-scope row (false → 403).
    /// Not applied to list; use [`ModelResource::scope`] to restrict lists.
    fn object_permission(&self, _caller: &Caller, _op: Operation, _model: &Self::Model) -> bool {
        true
    }

    /// The row policy shared with the admin adapter (ADR-0020), if any. When set, its
    /// [`on_create`](RowPolicy::on_create) hook runs on every create after
    /// [`before_create`](ModelResource::before_create) and before model validation, exactly as on the admin
    /// surface (superusers bypass it). It does **not** replace [`scope`](ModelResource::scope): read and
    /// write visibility stays in `scope`, which may call the same policy's condition.
    fn row_policy(&self) -> Option<&dyn RowPolicy> {
        None
    }

    /// Filter / ordering / search allowlists. Default: the model metadata's own flags (equality filters only).
    fn query_spec(&self) -> QuerySpec {
        QuerySpec::from_meta(&<Self::Model as AdminModel>::META)
    }

    fn pagination(&self) -> Box<dyn Pagination> {
        Box::new(PageNumberPagination::default())
    }

    /// Related response fields clients may expand with `?include=field,other`.
    /// Closed by default: every field must be named explicitly.
    fn include_spec(&self) -> IncludeSpec {
        IncludeSpec::closed()
    }

    /// Serialize a page or single object, optionally loading allowlisted related objects in batches.
    /// The default mapping is sufficient for resources that do not expose `include` fields.
    async fn serialize_many(
        &self,
        _ctx: &Ctx<'_>,
        models: &[Self::Model],
        include: &IncludeSet,
    ) -> Result<Vec<Self::Response>, RestError> {
        if !include.is_empty() {
            return Err(RestError::internal(
                "resource declares related fields but does not implement ModelResource::serialize_many",
            ));
        }
        Ok(models.iter().map(|model| self.to_response(model)).collect())
    }

    // ----- hooks (business logic extension points) -----

    async fn before_create(&self, _ctx: &Ctx<'_>, _active: &mut Self::Active) -> Result<(), RestError> {
        Ok(())
    }

    async fn before_update(
        &self,
        _ctx: &Ctx<'_>,
        _current: &Self::Model,
        _active: &mut Self::Active,
    ) -> Result<(), RestError> {
        Ok(())
    }

    async fn before_destroy(&self, _ctx: &Ctx<'_>, _current: &Self::Model) -> Result<(), RestError> {
        Ok(())
    }
}

/// Which operations a ViewSet exposes. Everything not listed is not routed (405) nor documented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Operations(u8);

impl Operations {
    pub const NONE: Operations = Operations(0);
    pub const LIST: Operations = Operations(1);
    pub const RETRIEVE: Operations = Operations(2);
    pub const CREATE: Operations = Operations(4);
    pub const UPDATE: Operations = Operations(8);
    pub const PARTIAL_UPDATE: Operations = Operations(16);
    pub const DESTROY: Operations = Operations(32);
    pub const READ_ONLY: Operations = Operations(1 | 2);
    pub const ALL: Operations = Operations(1 | 2 | 4 | 8 | 16 | 32);

    pub const fn union(self, other: Operations) -> Operations {
        Operations(self.0 | other.0)
    }

    pub const fn contains(self, other: Operations) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for Operations {
    type Output = Operations;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

/// Whether writes to existing objects must carry `If-Match`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IfMatch {
    /// Missing header → 428. **Default**, like the admin API.
    Required,
    /// Checked when present; last write wins otherwise.
    Optional,
}

/// Builder: a resource plus how it is exposed.
pub struct ViewSet<R: ModelResource> {
    resource: R,
    db: DatabaseConnection,
    operations: Operations,
    if_match: IfMatch,
    media: Option<Arc<dyn Storage>>,
    pub(crate) actions: Vec<ActionRoute<R>>,
}

impl<R: ModelResource> ViewSet<R> {
    /// All six standard operations (a `ModelViewSet`).
    pub fn new(resource: R, db: DatabaseConnection) -> Self {
        Self {
            resource,
            db,
            operations: Operations::ALL,
            if_match: IfMatch::Required,
            media: None,
            actions: vec![],
        }
    }

    /// Expose only these operations (what the generic views in [`crate::views`] do).
    pub fn operations(mut self, operations: Operations) -> Self {
        self.operations = operations;
        self
    }

    pub fn if_match(mut self, policy: IfMatch) -> Self {
        self.if_match = policy;
        self
    }

    /// Where the files of the model's `#[admin(file)]` and `#[admin(image)]` fields are kept. Each of them gets
    /// `GET`, `PUT` (multipart upload) and `DELETE /{slug}/{id}/{field}`, as far as the ViewSet has the retrieve
    /// and partial-update operations, and deleting a record deletes its files. Required for models with such fields.
    pub fn media(mut self, storage: Arc<dyn Storage>) -> Self {
        self.media = Some(storage);
        self
    }

    /// Register a custom action (see [`crate::actions`]).
    pub fn action(mut self, action: ActionRoute<R>) -> Self {
        self.actions.push(action);
        self
    }

    pub(crate) fn into_parts(self) -> (Arc<Handle<R>>, Operations, Vec<ActionRoute<R>>) {
        let h = Handle::new(self.resource, self.db, self.if_match, self.media);
        (Arc::new(h), self.operations, self.actions)
    }
}

/// The runtime half of a ViewSet, shared by its handlers (and handed to custom actions).
pub struct Handle<R: ModelResource> {
    pub(crate) resource: R,
    pub(crate) db: DatabaseConnection,
    pub(crate) slug: &'static str,
    pub(crate) meta: &'static ModelMeta,
    pub(crate) query: QuerySpec,
    pub(crate) pagination: Box<dyn Pagination>,
    pub(crate) includes: IncludeSpec,
    pub(crate) if_match: IfMatch,
    pub(crate) media: Option<Arc<dyn Storage>>,
    writable: [Option<BTreeSet<String>>; 3],
    /// Bounded-staleness cache for list totals (M6-06). Writes invalidate the
    /// model's entries; the TTL bounds staleness for cross-process deployments.
    counts: CountCache,
}

impl<R: ModelResource> Handle<R> {
    fn new(resource: R, db: DatabaseConnection, if_match: IfMatch, media: Option<Arc<dyn Storage>>) -> Self {
        let meta = &<R::Model as AdminModel>::META;
        Self {
            query: resource.query_spec(),
            pagination: resource.pagination(),
            includes: resource.include_spec(),
            slug: meta.slug,
            meta,
            writable: [
                writable_fields::<R::Create>(),
                writable_fields::<R::Update>(),
                writable_fields::<R::Patch>(),
            ],
            resource,
            db,
            if_match,
            media,
            counts: CountCache::default(),
        }
    }

    /// The list-total cache key for `caller` and `query`: everything that changes
    /// the counted set (model, row-policy identity, filters, search). Paging and
    /// ordering never change the total and stay out of the key (M6-06).
    fn count_cache_key(&self, caller: &Caller, query: &ParsedQuery) -> String {
        let identity = caller_identity_key(&caller.row_caller());
        count_key(&[self.slug, &identity, &query.count_fingerprint()])
    }

    /// Drop every cached total for this model after a successful write.
    fn invalidate_counts(&self) {
        self.counts.invalidate_prefix(&count_key(&[self.slug]));
    }

    /// Delete the files of records that no longer exist.
    async fn discard_files(&self, deleted: &[JsonMap]) {
        if let Some(storage) = &self.media {
            let keys: Vec<_> = deleted.iter().flat_map(|r| files_of(self.meta, r)).collect();
            discard(&**storage, keys).await;
        }
    }

    pub fn resource(&self) -> &R {
        &self.resource
    }

    pub fn db(&self) -> &DatabaseConnection {
        &self.db
    }

    pub fn ctx<'a>(&'a self, caller: &'a Caller) -> Ctx<'a> {
        Ctx { caller, db: &self.db }
    }

    /// Authorize `op` for `caller` against the resource's policy.
    pub fn authorize(&self, caller: &Caller, op: Operation) -> Result<(), RestError> {
        caller.require(self.resource.permission(op), self.slug, op)
    }

    /// Load one row through the query scope, then apply the object-level permission.
    pub async fn load(&self, caller: &Caller, op: Operation, id: &str) -> Result<R::Model, RestError> {
        self.load_on(caller, op, id, &self.db).await
    }

    async fn load_on<C: ConnectionTrait>(
        &self,
        caller: &Caller,
        op: Operation,
        id: &str,
        db: &C,
    ) -> Result<R::Model, RestError> {
        let pk: R::Pk = id.parse().map_err(|_| RestError::NotFound)?;
        let select = self.resource.scope(caller, <EntityOf<R>>::find());
        let model = select
            .filter(<R::Model as AdminModel>::pk_column().eq(pk_value(pk)))
            .one(db)
            .await
            .map_err(RestError::internal)?
            .ok_or(RestError::NotFound)?;
        if !self.resource.object_permission(caller, op, &model) {
            return Err(RestError::PermissionDenied);
        }
        Ok(model)
    }

    /// Render a model through the response DTO.
    pub fn render(&self, model: &R::Model) -> Result<Value, RestError> {
        serde_json::to_value(self.resource.to_response(model)).map_err(RestError::internal)
    }

    async fn render_many(
        &self,
        caller: &Caller,
        models: &[R::Model],
        include: &IncludeSet,
    ) -> Result<Vec<Value>, RestError> {
        let responses = self.resource.serialize_many(&self.ctx(caller), models, include).await?;
        if responses.len() != models.len() {
            return Err(RestError::internal(
                "ModelResource::serialize_many returned a different number of responses than models",
            ));
        }
        responses
            .into_iter()
            .map(|response| serde_json::to_value(response).map_err(RestError::internal))
            .collect()
    }

    /// `200` JSON response with the model's `ETag`.
    pub fn respond(&self, status: StatusCode, model: &R::Model) -> Result<Response, RestError> {
        let mut res = (status, Json(self.render(model)?)).into_response();
        set_etag(&mut res, &model.to_record());
        Ok(res)
    }

    /// Check `If-Match` against the loaded object. Returns the expected ETag when the write must be
    /// conditional.
    pub fn precondition(&self, headers: &HeaderMap, current: &R::Model) -> Result<Option<String>, RestError> {
        match (if_match(headers)?, self.if_match) {
            (Some(expected), _) => {
                if expected != etag(&current.to_record()) {
                    return Err(RestError::PreconditionFailed);
                }
                Ok(Some(expected))
            }
            (None, IfMatch::Required) => Err(RestError::PreconditionRequired),
            (None, IfMatch::Optional) => Ok(None),
        }
    }

    /// The conditional write used by PUT, PATCH and custom actions: build an active model from `current`,
    /// let `mutate` change it, run the resource hook, and write with `WHERE <row unchanged>` when
    /// `conditional`, so a concurrent change is detected atomically (412), not by check-then-act.
    pub async fn save(
        &self,
        caller: &Caller,
        services: &RestServices,
        event: &str,
        current: &R::Model,
        conditional: bool,
        mutate: impl FnOnce(&R, &mut R::Active) + Send,
    ) -> Result<R::Model, RestError> {
        let before = current.to_record();
        let mut active: R::Active = current.clone().into_active_model();
        mutate(&self.resource, &mut active);
        self.resource.before_update(&self.ctx(caller), current, &mut active).await?;
        if !active.is_changed() {
            // Nothing to write (e.g. an empty PATCH): return the object as it is, with no audit entry. This also
            // avoids SeaORM's no-op path, whose differently typed re-select breaks PostgreSQL's statement cache.
            return Ok(current.clone());
        }
        let txn = self.db.begin().await.map_err(RestError::internal)?;
        let candidate = R::Model::active_record(&active);
        validate_candidate::<R::Model, _>(&txn, &candidate).await?;
        let mut update = <EntityOf<R>>::update(active).validate().map_err(RestError::internal)?;
        if conditional {
            update = update.filter(unchanged::<R::Model>(&before)?);
        }
        let after = match update.exec(&txn).await {
            Ok(m) => m,
            Err(DbErr::RecordNotUpdated) => {
                // Zero rows matched: deleted, or changed since we read it.
                drop(txn);
                let pk = before.get(self.meta.primary_key().name).cloned().unwrap_or(Value::Null);
                return Err(if self.exists(&pk).await? {
                    RestError::PreconditionFailed
                } else {
                    RestError::NotFound
                });
            }
            Err(e) => return Err(write_error(e)),
        };
        let after_rec = after.to_record();
        audit_in_transaction(
            services,
            caller,
            &txn,
            event,
            self.slug,
            pk_of(self.meta, &after_rec),
            Some(json!({ "via": "rest", "changes": diff(&before, &after_rec) })),
        )
        .await?;
        txn.commit().await.map_err(RestError::internal)?;
        self.invalidate_counts();
        Ok(after)
    }

    async fn exists(&self, pk: &Value) -> Result<bool, RestError> {
        let raw = match pk {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            _ => return Ok(false),
        };
        let Some(v) = R::Model::parse_pk(&raw) else { return Ok(false) };
        let n = <EntityOf<R>>::find()
            .filter(<R::Model as AdminModel>::pk_column().eq(v))
            .count(&self.db)
            .await
            .map_err(RestError::internal)?;
        Ok(n > 0)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BulkTarget {
    id: Value,
    etag: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BulkUpdateRequest {
    items: Vec<BulkTarget>,
    changes: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BulkDeleteRequest {
    items: Vec<BulkTarget>,
}

fn parse_bulk<T: DeserializeOwned>(value: Value) -> Result<T, RestError> {
    serde_json::from_value(value).map_err(|_| RestError::invalid("The bulk request body is malformed."))
}

fn validate_bulk_targets(items: Vec<BulkTarget>) -> Result<Vec<(String, String)>, RestError> {
    if items.is_empty() || items.len() > MAX_BULK_ITEMS {
        return Err(RestError::invalid(format!(
            "Bulk requests must contain between 1 and {MAX_BULK_ITEMS} records."
        )));
    }
    let mut seen = BTreeSet::new();
    let mut targets = Vec::with_capacity(items.len());
    for item in items {
        let id = match item.id {
            Value::String(value) => value,
            Value::Number(value) => value.to_string(),
            _ => return Err(RestError::invalid("Bulk record ids must be strings or integers.")),
        };
        if id.is_empty() || id.chars().count() > 200 || !seen.insert(id.clone()) {
            return Err(RestError::invalid("Bulk record ids must be non-empty and unique."));
        }
        let expected = item
            .etag
            .strip_prefix('"')
            .and_then(|tag| tag.strip_suffix('"'))
            .filter(|tag| tag.len() == 32 && tag.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| RestError::invalid("Every bulk record needs a quoted strong ETag."))?;
        targets.push((id, expected.to_owned()));
    }
    Ok(targets)
}

// ----- helpers ---------------------------------------------------------------

/// The primary key as a bind value, with every integer width widened to `BigInt`.
///
/// The admin adapter binds ids as `i64`. On PostgreSQL sqlx caches prepared statements per connection by SQL
/// text *including the parameter's type*, so REST binding the same `WHERE id = $1` as `int4` made the admin's
/// `int8` execution fail with "incorrect binary data format" on a shared pool (found by the cross-API tests on
/// PostgreSQL). Using one type everywhere keeps both code paths on the same cached statement.
fn pk_value<P: Into<SeaValue>>(pk: P) -> SeaValue {
    match pk.into() {
        SeaValue::TinyInt(Some(n)) => SeaValue::BigInt(Some(i64::from(n))),
        SeaValue::SmallInt(Some(n)) => SeaValue::BigInt(Some(i64::from(n))),
        SeaValue::Int(Some(n)) => SeaValue::BigInt(Some(i64::from(n))),
        SeaValue::TinyUnsigned(Some(n)) => SeaValue::BigInt(Some(i64::from(n))),
        SeaValue::SmallUnsigned(Some(n)) => SeaValue::BigInt(Some(i64::from(n))),
        SeaValue::Unsigned(Some(n)) => SeaValue::BigInt(Some(i64::from(n))),
        other => other,
    }
}

fn set_etag(res: &mut Response, record: &JsonMap) {
    if let Ok(v) = HeaderValue::from_str(&quote_etag(&etag(record))) {
        res.headers_mut().insert(header::ETAG, v);
    }
}

fn representation_etag(record: &JsonMap, body: &Value) -> String {
    let mut representation = JsonMap::new();
    representation.insert("record".into(), Value::Object(record.clone()));
    representation.insert("response".into(), body.clone());
    quote_etag(&etag(&representation))
}

pub(crate) fn set_etag_value(res: &mut Response, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        res.headers_mut().insert(header::ETAG, value);
    }
}

pub(crate) fn pk_of(meta: &ModelMeta, record: &JsonMap) -> Option<i64> {
    record.get(meta.primary_key().name).and_then(Value::as_i64)
}

fn diff(before: &JsonMap, after: &JsonMap) -> Value {
    let mut out = serde_json::Map::new();
    for (k, new) in after {
        let old = before.get(k).unwrap_or(&Value::Null);
        if old != new {
            out.insert(k.clone(), json!({ "from": clip(old), "to": clip(new) }));
        }
    }
    Value::Object(out)
}

/// Audit rows keep a bounded copy of long strings.
fn clip(v: &Value) -> Value {
    match v {
        Value::String(s) if s.chars().count() > 1000 => Value::String(format!(
            "{}…[truncated, {} chars total]",
            s.chars().take(1000).collect::<String>(),
            s.chars().count()
        )),
        other => other.clone(),
    }
}

fn clip_record(r: &JsonMap) -> Value {
    Value::Object(r.iter().map(|(k, v)| (k.clone(), clip(v))).collect())
}

/// Database failures the *client* can cause become 409; everything else is an opaque 500.
pub(crate) fn write_error(e: DbErr) -> RestError {
    if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) {
        RestError::Conflict("A record with the same unique value already exists.".into())
    } else if is_foreign_key_violation(&e) {
        RestError::Conflict("A related record does not exist.".into())
    } else {
        RestError::internal(e)
    }
}

fn delete_error(e: DbErr) -> RestError {
    if is_foreign_key_violation(&e) {
        RestError::Conflict("This record is still referenced by other records and cannot be deleted.".into())
    } else {
        RestError::internal(e)
    }
}

// ----- handlers ----------------------------------------------------------------

async fn list_h<R: ModelResource>(
    State(h): State<Arc<Handle<R>>>,
    caller: Caller,
    OriginalUri(uri): OriginalUri,
    QueryPairs(pairs): QueryPairs,
) -> Result<Response, RestError> {
    h.authorize(&caller, Operation::List)?;
    let mut params = Params::new(pairs.clone())?;
    let page = h.pagination.parse(&mut params)?;
    let include = h.includes.parse(&mut params)?;
    let query = h.query.parse(params)?;
    // Scope first, then filter, then count: the total never includes rows the caller may not see.
    let select = h.resource.scope(&caller, <EntityOf<R>>::find());
    let select = query.filter::<R::Model>(&h.query, select)?;
    // The total is cached per query shape for a bounded time (M6-06): repeated
    // identical queries skip the O(N) count scan; writes invalidate the model's
    // entries, so a write followed by a list is always exact.
    let cache_key = h.count_cache_key(&caller, &query);
    let total = match h.counts.get(&cache_key) {
        Some(total) => total,
        None => {
            let total = select.clone().count(&h.db).await.map_err(RestError::internal)?;
            h.counts.set(&cache_key, total);
            total
        }
    };
    let (rows, has_more) = if let Some(cursor) = &page.cursor {
        let mut select = select;
        if let Some(raw) = &cursor.value {
            let value = R::Model::parse_pk(raw).ok_or_else(|| RestError::invalid("cursor is invalid."))?;
            let column = <R::Model as AdminModel>::pk_column();
            select = if cursor.reverse {
                select.filter(column.gt(value))
            } else {
                select.filter(column.lt(value))
            };
        }
        let column = <R::Model as AdminModel>::pk_column();
        let select = if cursor.reverse { select.order_by_asc(column) } else { select.order_by_desc(column) };
        let mut rows = select.limit(page.page_size + 1).all(&h.db).await.map_err(RestError::internal)?;
        let has_more = rows.len() as u64 > page.page_size;
        rows.truncate(page.page_size as usize);
        if cursor.reverse {
            rows.reverse();
        }
        (rows, has_more)
    } else {
        let rows = query
            .order::<R::Model>(select)
            .limit(page.page_size)
            .offset(page.offset)
            .all(&h.db)
            .await
            .map_err(RestError::internal)?;
        (rows, false)
    };
    let primary_key = h.meta.primary_key().name;
    let first = rows.first().and_then(|model| model.to_record().get(primary_key).map(cursor_value));
    let last = rows.last().and_then(|model| model.to_record().get(primary_key).map(cursor_value));
    let results = h.render_many(&caller, &rows, &include).await?;
    let data = PageData { results, first, last, has_more };
    Ok(Json(h.pagination.envelope(&page, total, data, uri.path(), &pairs)).into_response())
}

fn cursor_value(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), ToOwned::to_owned)
}

async fn retrieve_h<R: ModelResource>(
    State(h): State<Arc<Handle<R>>>,
    caller: Caller,
    Path(id): Path<String>,
    QueryPairs(pairs): QueryPairs,
    headers: HeaderMap,
) -> Result<Response, RestError> {
    h.authorize(&caller, Operation::Retrieve)?;
    let mut params = Params::new(pairs)?;
    let include = h.includes.parse(&mut params)?;
    if let Some((name, _)) = params.rest().into_iter().next() {
        return Err(RestError::invalid(format!(
            "Unknown query parameter '{}'.",
            name.chars().take(60).collect::<String>()
        )));
    }
    let model = h.load(&caller, Operation::Retrieve, &id).await?;
    let record = model.to_record();
    let body = h
        .render_many(&caller, std::slice::from_ref(&model), &include)
        .await?
        .pop()
        .ok_or_else(|| RestError::internal("serializer returned no response"))?;
    let (validator, response_etag) = if include.is_empty() {
        let quoted = quote_etag(&etag(&record));
        (quoted.clone(), quoted)
    } else {
        let quoted = representation_etag(&record, &body);
        (quoted.clone(), format!("W/{quoted}"))
    };
    if caravel_http::if_none_match(&headers, &validator) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        set_etag_value(&mut response, &response_etag);
        return Ok(response);
    }
    let mut response = (StatusCode::OK, Json(body)).into_response();
    set_etag_value(&mut response, &response_etag);
    Ok(response)
}

async fn create_h<R: ModelResource>(
    State(h): State<Arc<Handle<R>>>,
    Extension(services): Extension<RestServices>,
    caller: Caller,
    req: Request,
) -> Result<Response, RestError> {
    h.authorize(&caller, Operation::Create)?;
    let collection = req.uri().path().to_owned();
    let dto: R::Create = parse_dto_with(read_json(req).await?, h.writable[0].as_ref())?;
    let mut active = h.resource.create(dto);
    R::Model::prepare_create(&mut active);
    h.resource.before_create(&h.ctx(&caller), &mut active).await?;
    if let Some(policy) = h.resource.row_policy() {
        let before = R::Model::active_record(&active);
        let mut values = before.clone();
        caravel_core::apply_create_policy(Some(policy), &caller.row_caller(), &mut values)?;
        let changed: JsonMap = values.into_iter().filter(|(k, v)| before.get(k) != Some(v)).collect();
        if !changed.is_empty() {
            R::Model::apply(&mut active, &changed)?;
        }
    }
    let txn = h.db.begin().await.map_err(RestError::internal)?;
    let candidate = R::Model::active_record(&active);
    validate_candidate::<R::Model, _>(&txn, &candidate).await?;
    let model = active.insert(&txn).await.map_err(write_error)?;
    let record = model.to_record();
    audit_in_transaction(
        &services,
        &caller,
        &txn,
        "create",
        h.slug,
        pk_of(h.meta, &record),
        Some(json!({ "via": "rest", "record": clip_record(&record) })),
    )
    .await?;
    txn.commit().await.map_err(RestError::internal)?;
    h.invalidate_counts();
    let mut res = h.respond(StatusCode::CREATED, &model)?;
    if let Some(id) =
        record.get(h.meta.primary_key().name).map(|v| v.to_string().trim_matches('"').to_owned())
    {
        let slash = if collection.ends_with('/') { "/" } else { "" };
        let last = collection.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        if let Ok(v) = HeaderValue::from_str(&format!("{last}/{id}{slash}")) {
            res.headers_mut().insert(header::LOCATION, v);
        }
    }
    Ok(res)
}

async fn update_h<R: ModelResource>(
    State(h): State<Arc<Handle<R>>>,
    Extension(services): Extension<RestServices>,
    caller: Caller,
    Path(id): Path<String>,
    req: Request,
) -> Result<Response, RestError> {
    h.authorize(&caller, Operation::Update)?;
    let current = h.load(&caller, Operation::Update, &id).await?;
    let conditional = h.precondition(req.headers(), &current)?.is_some();
    let dto: R::Update = parse_dto_with(read_json(req).await?, h.writable[1].as_ref())?;
    let saved = h.save(&caller, &services, "update", &current, conditional, |r, a| r.update(a, dto)).await?;
    h.respond(StatusCode::OK, &saved)
}

async fn patch_h<R: ModelResource>(
    State(h): State<Arc<Handle<R>>>,
    Extension(services): Extension<RestServices>,
    caller: Caller,
    Path(id): Path<String>,
    req: Request,
) -> Result<Response, RestError> {
    h.authorize(&caller, Operation::PartialUpdate)?;
    let current = h.load(&caller, Operation::PartialUpdate, &id).await?;
    let conditional = h.precondition(req.headers(), &current)?.is_some();
    let dto: R::Patch = parse_dto_with(read_json(req).await?, h.writable[2].as_ref())?;
    let saved = h.save(&caller, &services, "update", &current, conditional, |r, a| r.patch(a, dto)).await?;
    h.respond(StatusCode::OK, &saved)
}

async fn destroy_h<R: ModelResource>(
    State(h): State<Arc<Handle<R>>>,
    Extension(services): Extension<RestServices>,
    caller: Caller,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, RestError> {
    h.authorize(&caller, Operation::Destroy)?;
    let current = h.load(&caller, Operation::Destroy, &id).await?;
    let conditional = h.precondition(&headers, &current)?.is_some();
    h.resource.before_destroy(&h.ctx(&caller), &current).await?;
    let before = current.to_record();
    let pk: R::Pk = id.parse().map_err(|_| RestError::NotFound)?;
    let mut del = <EntityOf<R>>::delete_many().filter(<R::Model as AdminModel>::pk_column().eq(pk_value(pk)));
    if conditional {
        del = del.filter(unchanged::<R::Model>(&before)?);
    }
    let txn = h.db.begin().await.map_err(RestError::internal)?;
    let res = del.exec(&txn).await.map_err(delete_error)?;
    if res.rows_affected == 0 {
        drop(txn);
        let pk = before.get(h.meta.primary_key().name).cloned().unwrap_or(Value::Null);
        return Err(if h.exists(&pk).await? { RestError::PreconditionFailed } else { RestError::NotFound });
    }
    audit_in_transaction(
        &services,
        &caller,
        &txn,
        "delete",
        h.slug,
        pk_of(h.meta, &before),
        Some(json!({ "via": "rest", "record": clip_record(&before) })),
    )
    .await?;
    txn.commit().await.map_err(RestError::internal)?;
    h.invalidate_counts();
    h.discard_files(&[before]).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn bulk_update_h<R: ModelResource>(
    State(h): State<Arc<Handle<R>>>,
    Extension(services): Extension<RestServices>,
    caller: Caller,
    req: Request,
) -> Result<Response, RestError> {
    h.authorize(&caller, Operation::PartialUpdate)?;
    let body: BulkUpdateRequest = parse_bulk(read_json(req).await?)?;
    let targets = validate_bulk_targets(body.items)?;
    if !body.changes.as_object().is_some_and(|changes| !changes.is_empty()) {
        return Err(RestError::invalid("Bulk update changes must be a non-empty object."));
    }
    let txn = h.db.begin().await.map_err(RestError::internal)?;
    let mut models = Vec::with_capacity(targets.len());
    let mut updated = 0_usize;
    for (id, expected) in targets {
        let current = h.load_on(&caller, Operation::PartialUpdate, &id, &txn).await?;
        let before = current.to_record();
        if etag(&before) != expected {
            return Err(RestError::PreconditionFailed);
        }
        let dto: R::Patch = parse_dto_with(body.changes.clone(), h.writable[2].as_ref())?;
        let mut active: R::Active = current.clone().into_active_model();
        h.resource.patch(&mut active, dto);
        h.resource.before_update(&h.ctx(&caller), &current, &mut active).await?;
        if !active.is_changed() {
            models.push(current);
            continue;
        }
        let candidate = R::Model::active_record(&active);
        validate_candidate::<R::Model, _>(&txn, &candidate).await?;
        let update = <EntityOf<R>>::update(active)
            .validate()
            .map_err(RestError::internal)?
            .filter(unchanged::<R::Model>(&before)?);
        let after = match update.exec(&txn).await {
            Ok(model) => model,
            Err(DbErr::RecordNotUpdated) => return Err(RestError::PreconditionFailed),
            Err(error) => return Err(write_error(error)),
        };
        let after_record = after.to_record();
        audit_in_transaction(
            &services,
            &caller,
            &txn,
            "update",
            h.slug,
            pk_of(h.meta, &after_record),
            Some(json!({ "via": "rest", "bulk": true, "changes": diff(&before, &after_record) })),
        )
        .await?;
        updated += 1;
        models.push(after);
    }
    txn.commit().await.map_err(RestError::internal)?;
    h.invalidate_counts();
    let results = h.render_many(&caller, &models, &IncludeSet::default()).await?;
    Ok(Json(json!({ "updated": updated, "results": results })).into_response())
}

async fn bulk_delete_h<R: ModelResource>(
    State(h): State<Arc<Handle<R>>>,
    Extension(services): Extension<RestServices>,
    caller: Caller,
    req: Request,
) -> Result<Response, RestError> {
    h.authorize(&caller, Operation::Destroy)?;
    let body: BulkDeleteRequest = parse_bulk(read_json(req).await?)?;
    let targets = validate_bulk_targets(body.items)?;
    let count = targets.len();
    let mut deleted = Vec::with_capacity(count);
    let txn = h.db.begin().await.map_err(RestError::internal)?;
    for (id, expected) in targets {
        let current = h.load_on(&caller, Operation::Destroy, &id, &txn).await?;
        let before = current.to_record();
        if etag(&before) != expected {
            return Err(RestError::PreconditionFailed);
        }
        h.resource.before_destroy(&h.ctx(&caller), &current).await?;
        let pk: R::Pk = id.parse().map_err(|_| RestError::NotFound)?;
        let result = <EntityOf<R>>::delete_many()
            .filter(<R::Model as AdminModel>::pk_column().eq(pk_value(pk)))
            .filter(unchanged::<R::Model>(&before)?)
            .exec(&txn)
            .await
            .map_err(delete_error)?;
        if result.rows_affected == 0 {
            return Err(RestError::PreconditionFailed);
        }
        audit_in_transaction(
            &services,
            &caller,
            &txn,
            "delete",
            h.slug,
            pk_of(h.meta, &before),
            Some(json!({ "via": "rest", "bulk": true, "record": clip_record(&before) })),
        )
        .await?;
        deleted.push(before);
    }
    txn.commit().await.map_err(RestError::internal)?;
    h.invalidate_counts();
    h.discard_files(&deleted).await;
    Ok(Json(json!({ "deleted": count })).into_response())
}

// ----- registration ---------------------------------------------------------------

pub(crate) fn endpoint(
    path: &str,
    method: HttpMethod,
    op: utoipa::openapi::path::Operation,
    schemas: Schemas,
    router: MethodRouter<()>,
) -> UtoipaMethodRouter<()> {
    let mut paths = Paths::new();
    paths.add_path_operation(path, vec![method], op);
    (schemas.into_vec(), paths, router)
}

pub(crate) fn pk_schema(meta: &ModelMeta) -> Value {
    match meta.primary_key().kind {
        FieldKind::Integer => json!({ "type": "integer", "format": "int64" }),
        FieldKind::Uuid => json!({ "type": "string", "format": "uuid" }),
        _ => json!({ "type": "string" }),
    }
}

fn bulk_targets_schema(id: Value) -> Value {
    json!({
        "type": "array",
        "minItems": 1,
        "maxItems": MAX_BULK_ITEMS,
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "etag"],
            "properties": {
                "id": id,
                "etag": {
                    "type": "string",
                    "description": "Quoted strong ETag from the current unexpanded object response.",
                    "pattern": "^\\\"[0-9a-fA-F]{32}\\\"$",
                },
            },
        },
    })
}

impl<R: ModelResource> ViewSet<R> {
    /// Build the routes and their OpenAPI operations from the same values.
    pub(crate) fn endpoints_for(self) -> Result<Vec<UtoipaMethodRouter<()>>, BuildError> {
        let (h, ops, actions) = self.into_parts();
        let meta = h.meta;
        let slug = h.slug;
        let collection = format!("/{slug}");
        let bulk = format!("/{slug}/bulk");
        let detail = format!("/{slug}/{{id}}");
        let id_param = path_param("id", pk_schema(meta));
        let invalid = |m: String| BuildError::Invalid(format!("resource '{slug}': {m}"));

        h.query.check_against(meta).map_err(invalid)?;
        let mut out = vec![];
        let required_if_match = h.if_match == IfMatch::Required;

        let sec = |op: Operation| security(h.resource.permission(op), slug, op);
        let policy_note = |op: Operation| format!("Access: {}.", h.resource.permission(op).describe());
        let build = |d: OpDoc| d.build().map_err(invalid);

        if ops.contains(Operations::LIST) {
            let mut s = Schemas::new();
            let item = s.add::<R::Response>();
            let page_name = format!("{}Page", <R::Response as ToSchema>::name());
            let page = s.add_json(&page_name, h.pagination.envelope_schema(item));
            let mut params = h.pagination.openapi_parameters();
            let mut query_params = h.query.openapi_parameters();
            if !h.pagination.supports_ordering() {
                query_params.retain(|parameter| parameter["name"] != "ordering");
            }
            params.extend(query_params);
            if let Some(include) = h.includes.openapi_parameter() {
                params.push(include);
            }
            let op = build(OpDoc {
                tag: slug.into(),
                id: format!("{slug}_list"),
                summary: format!("List {}", meta.verbose_name_plural),
                description: format!(
                    "Paginated. Filtering, ordering and search are allowlisted. {}",
                    policy_note(Operation::List)
                ),
                params,
                body: None,
                ok_status: 200,
                ok_description: "A page of results.".into(),
                ok_schema: Some(page),
                ok_headers: None,
                not_modified: false,
                problems: vec![400, 401, 403],
                security: sec(Operation::List),
            })?;
            out.push(endpoint(&collection, HttpMethod::Get, op, s, get(list_h::<R>).with_state(h.clone())));
        }
        if ops.contains(Operations::CREATE) {
            let mut s = Schemas::new();
            let body = s.add::<R::Create>();
            let ok = s.add::<R::Response>();
            let op = build(OpDoc {
                tag: slug.into(),
                id: format!("{slug}_create"),
                summary: format!("Create a {}", meta.verbose_name),
                description: policy_note(Operation::Create),
                params: vec![],
                body: Some(body),
                ok_status: 201,
                ok_description: "Created. `Location` and `ETag` headers are set.".into(),
                ok_schema: Some(ok),
                ok_headers: Some(etag_header()),
                not_modified: false,
                problems: vec![400, 401, 403, 409, 413, 415, 422],
                security: sec(Operation::Create),
            })?;
            out.push(endpoint(
                &collection,
                HttpMethod::Post,
                op,
                s,
                post(create_h::<R>).with_state(h.clone()),
            ));
        }
        if ops.contains(Operations::RETRIEVE) {
            let mut s = Schemas::new();
            let ok = s.add::<R::Response>();
            let op = build(OpDoc {
                tag: slug.into(),
                id: format!("{slug}_retrieve"),
                summary: format!("Retrieve a {}", meta.verbose_name),
                description: policy_note(Operation::Retrieve),
                params: {
                    let mut params = vec![id_param.clone(), if_none_match_param()];
                    if let Some(include) = h.includes.openapi_parameter() {
                        params.push(include);
                    }
                    params
                },
                body: None,
                ok_status: 200,
                ok_description: "The object. The `ETag` is strong without expansion and representation-specific weak when related fields are included.".into(),
                ok_schema: Some(ok),
                ok_headers: Some(etag_header()),
                not_modified: true,
                problems: vec![401, 403, 404],
                security: sec(Operation::Retrieve),
            })?;
            out.push(endpoint(&detail, HttpMethod::Get, op, s, get(retrieve_h::<R>).with_state(h.clone())));
        }
        if ops.contains(Operations::UPDATE) {
            let mut s = Schemas::new();
            let body = s.add::<R::Update>();
            let ok = s.add::<R::Response>();
            let op = build(OpDoc {
                tag: slug.into(),
                id: format!("{slug}_update"),
                summary: format!("Replace a {}", meta.verbose_name),
                description: format!(
                    "Full replacement: every writable field is required. {}",
                    policy_note(Operation::Update)
                ),
                params: vec![id_param.clone(), if_match_param(required_if_match)],
                body: Some(body),
                ok_status: 200,
                ok_description: "The updated object.".into(),
                ok_schema: Some(ok),
                ok_headers: Some(etag_header()),
                not_modified: false,
                problems: vec![400, 401, 403, 404, 409, 412, 413, 415, 422, 428],
                security: sec(Operation::Update),
            })?;
            out.push(endpoint(&detail, HttpMethod::Put, op, s, put(update_h::<R>).with_state(h.clone())));
        }
        if ops.contains(Operations::PARTIAL_UPDATE) {
            let mut s = Schemas::new();
            let body = s.add::<R::Patch>();
            let ok = s.add::<R::Response>();
            let op = build(OpDoc {
                tag: slug.into(),
                id: format!("{slug}_partial_update"),
                summary: format!("Partially update a {}", meta.verbose_name),
                description: format!(
                    "Only the fields present are changed; `null` clears a nullable field. {}",
                    policy_note(Operation::PartialUpdate)
                ),
                params: vec![id_param.clone(), if_match_param(required_if_match)],
                body: Some(body),
                ok_status: 200,
                ok_description: "The updated object.".into(),
                ok_schema: Some(ok),
                ok_headers: Some(etag_header()),
                not_modified: false,
                problems: vec![400, 401, 403, 404, 409, 412, 413, 415, 422, 428],
                security: sec(Operation::PartialUpdate),
            })?;
            out.push(endpoint(&detail, HttpMethod::Patch, op, s, patch(patch_h::<R>).with_state(h.clone())));

            let mut s = Schemas::new();
            let changes = s.add::<R::Patch>();
            let item = s.add::<R::Response>();
            let request_name = format!("{}BulkUpdate", <R::Response as ToSchema>::name());
            let response_name = format!("{}BulkUpdateResult", <R::Response as ToSchema>::name());
            let body = s.add_json(
                &request_name,
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["items", "changes"],
                    "properties": {
                        "items": bulk_targets_schema(pk_schema(meta)),
                        "changes": changes,
                    },
                }),
            );
            let ok = s.add_json(
                &response_name,
                json!({
                    "type": "object",
                    "required": ["updated", "results"],
                    "properties": {
                        "updated": { "type": "integer", "minimum": 0, "maximum": MAX_BULK_ITEMS },
                        "results": { "type": "array", "items": item },
                    },
                }),
            );
            let op = build(OpDoc {
                tag: slug.into(),
                id: format!("{slug}_bulk_update"),
                summary: format!("Update multiple {}", meta.verbose_name_plural),
                description: format!(
                    "Atomically applies one partial-update payload to 1–{MAX_BULK_ITEMS} records. Every item carries its own strong ETag; scope, object permission, hooks, validation and audit run per record. Any failure rolls back the whole request. {}",
                    policy_note(Operation::PartialUpdate)
                ),
                params: vec![],
                body: Some(body),
                ok_status: 200,
                ok_description: "The resulting objects and number of changed rows.".into(),
                ok_schema: Some(ok),
                ok_headers: None,
                not_modified: false,
                problems: vec![400, 401, 403, 404, 409, 412, 413, 415, 422],
                security: sec(Operation::PartialUpdate),
            })?;
            out.push(endpoint(
                &bulk,
                HttpMethod::Patch,
                op,
                s,
                patch(bulk_update_h::<R>).with_state(h.clone()),
            ));
        }
        if ops.contains(Operations::DESTROY) {
            let op = build(OpDoc {
                tag: slug.into(),
                id: format!("{slug}_destroy"),
                summary: format!("Delete a {}", meta.verbose_name),
                description: policy_note(Operation::Destroy),
                params: vec![id_param.clone(), if_match_param(required_if_match)],
                body: None,
                ok_status: 204,
                ok_description: "Deleted.".into(),
                ok_schema: None,
                ok_headers: None,
                not_modified: false,
                problems: vec![401, 403, 404, 409, 412, 428],
                security: sec(Operation::Destroy),
            })?;
            out.push(endpoint(
                &detail,
                HttpMethod::Delete,
                op,
                Schemas::new(),
                delete(destroy_h::<R>).with_state(h.clone()),
            ));

            let mut s = Schemas::new();
            let request_name = format!("{}BulkDelete", <R::Response as ToSchema>::name());
            let response_name = format!("{}BulkDeleteResult", <R::Response as ToSchema>::name());
            let body = s.add_json(
                &request_name,
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["items"],
                    "properties": { "items": bulk_targets_schema(pk_schema(meta)) },
                }),
            );
            let ok = s.add_json(
                &response_name,
                json!({
                    "type": "object",
                    "required": ["deleted"],
                    "properties": {
                        "deleted": { "type": "integer", "minimum": 1, "maximum": MAX_BULK_ITEMS },
                    },
                }),
            );
            let op = build(OpDoc {
                tag: slug.into(),
                id: format!("{slug}_bulk_delete"),
                summary: format!("Delete multiple {}", meta.verbose_name_plural),
                description: format!(
                    "Atomically deletes 1–{MAX_BULK_ITEMS} records. Every item carries its own strong ETag; scope, object permission, destroy hooks and audit run per record. Any failure rolls back the whole request. {}",
                    policy_note(Operation::Destroy)
                ),
                params: vec![],
                body: Some(body),
                ok_status: 200,
                ok_description: "The number of deleted rows.".into(),
                ok_schema: Some(ok),
                ok_headers: None,
                not_modified: false,
                problems: vec![400, 401, 403, 404, 409, 412, 413, 415],
                security: sec(Operation::Destroy),
            })?;
            out.push(endpoint(
                &bulk,
                HttpMethod::Delete,
                op,
                s,
                delete(bulk_delete_h::<R>).with_state(h.clone()),
            ));
        }
        out.extend(crate::files::endpoints(&h, ops)?);
        for a in actions {
            out.push(a.into_endpoint(&h)?);
        }
        if out.is_empty() {
            return Err(invalid("no operations are enabled".into()));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pk_values_are_widened() {
        assert_eq!(pk_value(5_i32), SeaValue::BigInt(Some(5)));
        assert_eq!(pk_value(5_u32), SeaValue::BigInt(Some(5)));
        assert_eq!(pk_value(5_i64), SeaValue::BigInt(Some(5)));
        assert_eq!(pk_value("x".to_owned()), SeaValue::String(Some("x".to_owned())));
    }
}
