use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::extract::{ConnectInfo, FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use caravel_core::{
    Filter, FilterOperator, JsonMap, ListQuery, MAX_BULK_ITEMS, ModelAdapter, ModelMeta, SortDirection,
    ValidationErrors,
};
use caravel_http::{ApiError, ApiJson, RateLimit};
use sea_orm::{ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect, TransactionTrait};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::accounts;
use crate::audit;
use crate::auth::{self, user};
use crate::export::export_records;
use crate::permissions::{Action, Permissions};
use crate::session::{self, Authed, SignedIn};
use crate::site::AdminState;

pub(crate) fn router() -> Router<AdminState> {
    Router::new()
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/session", get(current_session))
        .merge(accounts::router())
        .merge(crate::group_api::router())
        .merge(crate::token_api::router())
        .merge(crate::session_api::router())
        .merge(crate::reset_api::router())
        .merge(crate::totp_api::router())
        .route("/audit", get(audit_log))
        .route("/openapi.json", get(openapi_json))
        .route("/models", get(list_models))
        .route("/models/{slug}", get(model_meta))
        .route("/models/{slug}/records", get(list_records).post(create_record))
        .route("/models/{slug}/export", get(export_records))
        .route("/models/{slug}/records/bulk", patch(bulk_update_records).delete(bulk_delete_records))
        .merge(crate::matching::router())
        .merge(crate::files::router())
        .route("/models/{slug}/choices", get(related_choices))
        .route(
            "/models/{slug}/records/{id}",
            get(get_record).put(replace_record).patch(patch_record).delete(delete_record),
        )
}

// ----- auth ---------------------------------------------------------------

#[derive(Deserialize)]
struct LoginBody {
    username: String,
    password: String,
}

async fn login(
    State(state): State<AdminState>,
    headers: HeaderMap,
    ClientIp(ip): ClientIp,
    ApiJson(body): ApiJson<LoginBody>,
) -> Result<Response, ApiError> {
    if !caravel_http::origin_allowed(&headers, &state.config.trusted_origins) {
        return Err(ApiError::Forbidden("Cross-origin request rejected."));
    }
    match password_step(&state, ip, &body.username, body.password).await? {
        PasswordStep::SignedIn { user, token, csrf } => Ok(signed_in(&state, &user, &token, &csrf)),
        PasswordStep::CodeRequired(challenge) => Ok(crate::totp_api::code_required(&challenge)),
    }
}

/// What a right password leads to.
pub(crate) enum PasswordStep {
    SignedIn {
        user: Box<user::Model>,
        token: String,
        csrf: String,
    },
    /// The challenge for `totp_api::second_step`.
    CodeRequired(String),
}

/// The first step of a login, for the admin and for public pages ([`crate::AdminAccounts`]). The caller has refused
/// cross-origin requests. 401 for an unknown user, an inactive user and a wrong password alike.
pub(crate) async fn password_step(
    state: &AdminState,
    ip: Option<IpAddr>,
    username: &str,
    password: String,
) -> Result<PasswordStep, ApiError> {
    let user_key = login_key(username);
    check_budget(&*state.ip_limiter, &ip_key("ip", ip)).await?;
    check_budget(&*state.user_limiter, &user_key).await?;

    let found = user::Entity::find()
        .filter(user::Column::Username.eq(username))
        .one(&state.db)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "login lookup failed");
            ApiError::Internal
        })?
        .filter(|u| u.is_active);

    let verified = tokio::task::spawn_blocking(move || match found {
        Some(u) => auth::verify_password(&password, &u.password_hash).then_some(u),
        None => {
            auth::burn_verify(&password);
            None
        }
    })
    .await
    .map_err(|_| ApiError::Internal)?;

    let Some(user) = verified else {
        audit::record(&state.db, audit::Actor { user_id: None, username }, "login_failed", None, None, None)
            .await;
        return Err(ApiError::Unauthorized);
    };

    let Some((token, csrf)) = password_session(state, &user).await.map_err(|e| {
        tracing::error!(error = %e, "could not create session");
        ApiError::Internal
    })?
    else {
        // The password alone is no login: no session, and the attempt keeps counting until the code is right.
        return crate::totp_api::challenge(state, &user).await.map(PasswordStep::CodeRequired);
    };
    state.user_limiter.reset(&user_key).await;
    audit::record(&state.db, actor(&user), "login", None, None, None).await;
    Ok(PasswordStep::SignedIn { user: Box::new(user), token, csrf })
}

/// The limiter key of a peer's address. Callers without a known address share one.
pub(crate) fn ip_key(purpose: &str, ip: Option<IpAddr>) -> String {
    format!("{purpose}:{}", ip.map_or_else(|| "unknown".into(), |ip| ip.to_string()))
}

/// A session for an account that needs no code; `None` if two-factor login is enabled.
///
/// The session is written before the check, and the account row is locked in between (PostgreSQL; SQLite has one
/// writer). A second factor that is being enabled at the same time is therefore either seen here, or its
/// transaction finds this session and ends it (`totp_api::confirm`).
async fn password_session(
    state: &AdminState,
    user: &user::Model,
) -> Result<Option<(String, String)>, sea_orm::DbErr> {
    let txn = state.db.begin().await?;
    let created = session::create(&txn, user.id, &state.config).await?;
    user::Entity::find_by_id(user.id).lock_shared().one(&txn).await?;
    if crate::totp::find_active(&txn, user.id).await?.is_some() {
        txn.rollback().await?;
        return Ok(None);
    }
    txn.commit().await?;
    Ok(Some(created))
}

/// The answer to a completed login.
pub(crate) fn signed_in(state: &AdminState, user: &user::Model, token: &str, csrf: &str) -> Response {
    let mut res = Json(json!({ "user": { "username": user.username }, "csrf_token": csrf })).into_response();
    set_header(&mut res, header::SET_COOKIE, &session::set_cookie(token, &state.config));
    res
}

/// The per-username login budget. Bounded: an attacker-chosen username can be up to the body limit.
pub(crate) fn login_key(username: &str) -> String {
    let name: String = username.chars().take(auth::MAX_USERNAME_LEN).flat_map(char::to_lowercase).collect();
    format!("user:{name}")
}

/// Record an attempt; 429 once the budget is spent.
pub(crate) async fn check_budget(limiter: &dyn RateLimit, key: &str) -> Result<(), ApiError> {
    limiter
        .check(key)
        .await
        .map_err(|retry| ApiError::TooManyRequests { retry_after_secs: retry.as_secs().max(1) })
}

/// Peer address from the connection (not from forwarded headers, which a
/// client could forge). Behind a proxy this is the proxy's address, so the
/// per-IP limit degrades to a global one; the per-user limit still applies.
pub(crate) struct ClientIp(pub(crate) Option<IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(ClientIp(parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip())))
    }
}

/// For every account: one that may not use the admin can still end its session.
async fn logout(State(state): State<AdminState>, SignedIn(auth): SignedIn) -> Response {
    session::destroy(&state.db, &auth.token_hash).await;
    audit::record(&state.db, actor(&auth.user), "logout", None, None, None).await;
    let mut res = StatusCode::NO_CONTENT.into_response();
    set_header(&mut res, header::SET_COOKIE, &session::clear_cookie(&state.config));
    res
}

pub(crate) fn actor(u: &user::Model) -> audit::Actor<'_> {
    audit::Actor { user_id: Some(u.id), username: &u.username }
}

fn permissions_json(state: &AdminState, perms: &Permissions) -> serde_json::Value {
    let models: serde_json::Map<String, serde_json::Value> = state
        .models
        .iter()
        .map(|m| (m.meta().slug.to_owned(), json!(perms.actions_for(m.meta().slug))))
        .collect();
    json!({ "is_superuser": perms.is_superuser(), "models": models })
}

async fn current_session(State(state): State<AdminState>, auth: Authed) -> Json<serde_json::Value> {
    Json(json!({
        "user": { "username": auth.user.username },
        "csrf_token": auth.csrf_token,
        "permissions": permissions_json(&state, &auth.perms),
    }))
}

pub(crate) fn set_header(res: &mut Response, name: header::HeaderName, value: &str) {
    if let Ok(v) = HeaderValue::from_str(value) {
        res.headers_mut().insert(name, v);
    }
}

// ----- models -------------------------------------------------------------

/// Resolve a slug for `action`, enforcing permissions.
///
/// * unknown model, or the user can neither view it nor do `action` -> 404 (existence is not revealed)
/// * can view it but lacks `action` -> 403
pub(crate) fn model<'a>(
    state: &'a AdminState,
    auth: &Authed,
    slug: &str,
    action: Action,
) -> Result<&'a Arc<dyn ModelAdapter>, ApiError> {
    let m = state.models.iter().find(|m| m.meta().slug == slug).ok_or(ApiError::NotFound)?;
    if auth.perms.allows(slug, action) {
        Ok(m)
    } else if auth.perms.allows(slug, Action::View) {
        Err(ApiError::Forbidden("You do not have permission to do that."))
    } else {
        Err(ApiError::NotFound)
    }
}

fn quoted_etag(record: &JsonMap) -> String {
    format!("\"{}\"", caravel_core::etag(record))
}

/// A record response carrying its current `ETag`.
pub(crate) fn record_response(status: StatusCode, record: JsonMap) -> Response {
    let tag = quoted_etag(&record);
    let mut res = (status, Json(record)).into_response();
    set_header(&mut res, header::ETAG, &tag);
    res
}

/// The ETag the client says it holds. Mandatory for every update and delete.
/// Only a single strong validator is accepted (`*` and lists are not).
///
/// Re-exported as [`caravel_admin::if_match`]; API crates outside this one that
/// follow the admin's `If-Match` conventions (for example `caravel_tasks`'s jobs
/// dashboard) use it instead of reimplementing the 428/400 rules.
pub fn if_match(headers: &HeaderMap) -> Result<String, ApiError> {
    let raw = headers.get(header::IF_MATCH).ok_or(ApiError::PreconditionRequired)?;
    let raw = raw.to_str().map_err(|_| ApiError::BadRequest("Malformed If-Match header.".into()))?.trim();
    let tag = raw.strip_prefix("W/").unwrap_or(raw);
    tag.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned)
        .ok_or_else(|| ApiError::BadRequest("If-Match must be a single quoted ETag.".into()))
}

async fn list_models(State(state): State<AdminState>, auth: Authed) -> Json<serde_json::Value> {
    let visible: Vec<_> = state
        .models
        .iter()
        .map(|m| m.meta())
        .filter(|m| auth.perms.allows(m.slug, Action::View))
        .map(|m| visible_meta(&state, &auth, m))
        .collect();
    Json(json!({ "models": visible, "permissions": permissions_json(&state, &auth.perms) }))
}

fn visible_meta(state: &AdminState, auth: &Authed, meta: &caravel_core::ModelMeta) -> serde_json::Value {
    let mut value = json!(meta);
    if let Some(fields) = value["fields"].as_array_mut() {
        for field in fields {
            let slug = field["foreign_key"]["model"].as_str();
            if slug.is_some_and(|s| {
                !auth.perms.allows(s, Action::View) || !state.models.iter().any(|m| m.meta().slug == s)
            }) {
                field["foreign_key"] = serde_json::Value::Null;
            }
        }
    }
    value
}

async fn model_meta(
    State(state): State<AdminState>,
    auth: Authed,
    Path(slug): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    Ok(Json(visible_meta(&state, &auth, model(&state, &auth, &slug, Action::View)?.meta())))
}

pub(crate) fn parse_list_query(pairs: Vec<(String, String)>) -> Result<ListQuery, ApiError> {
    let mut q = ListQuery::default();
    let bad = |m: &str| ApiError::BadRequest(m.to_owned());
    for (k, v) in pairs {
        match k.as_str() {
            "page" => q.page = v.parse().map_err(|_| bad("page must be a positive integer"))?,
            "per_page" => q.per_page = v.parse().map_err(|_| bad("per_page must be a positive integer"))?,
            "sort" => {
                q.sort = Some(match v.strip_prefix('-') {
                    Some(f) => (f.to_owned(), SortDirection::Desc),
                    None => (v, SortDirection::Asc),
                });
            }
            "q" => q.search = Some(v).filter(|s| !s.is_empty()),
            other => match other.strip_prefix("filter.") {
                Some(raw) => {
                    let (field, operator) = if let Some(field) = raw.strip_suffix("__gte") {
                        (field, FilterOperator::Gte)
                    } else if let Some(field) = raw.strip_suffix("__lte") {
                        (field, FilterOperator::Lte)
                    } else {
                        (raw, FilterOperator::Exact)
                    };
                    if field.is_empty() {
                        return Err(bad("filter field must not be empty"));
                    }
                    if let Some(filter) =
                        q.filters.iter_mut().find(|f| f.field == field && f.operator == operator)
                    {
                        if operator != FilterOperator::Exact {
                            return Err(bad("range filter may be supplied only once"));
                        }
                        filter.values.push(v);
                    } else {
                        q.filters.push(Filter { field: field.to_owned(), operator, values: vec![v] });
                    }
                }
                None => return Err(bad("unknown query parameter")),
            },
        }
    }
    Ok(q)
}

async fn list_records(
    State(state): State<AdminState>,
    auth: Authed,
    Path(slug): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Result<Json<caravel_core::Page>, ApiError> {
    let query = parse_list_query(pairs)?;
    let caller = auth.row_caller();
    Ok(Json(model(&state, &auth, &slug, Action::View)?.list(&caller, &query).await?))
}

/// A bounded batch of target records for foreign-key labels. The target model's
/// own view grant is required even if the caller can edit a referencing model.
async fn related_choices(
    State(state): State<AdminState>,
    auth: Authed,
    Path(slug): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Result<Json<Vec<JsonMap>>, ApiError> {
    let adapter = model(&state, &auth, &slug, Action::View)?;
    let [(key, raw)] = pairs.as_slice() else {
        return Err(ApiError::BadRequest("Expected one ids query parameter.".into()));
    };
    if key != "ids" || raw.is_empty() {
        return Err(ApiError::BadRequest("Expected one ids query parameter.".into()));
    }
    let values: Vec<_> = raw.split(',').collect();
    if values.len() > 100 {
        return Err(ApiError::BadRequest("At most 100 ids are allowed.".into()));
    }
    let ids = values.iter().map(|value| (*value).to_owned()).collect::<Vec<_>>();
    let caller = auth.row_caller();
    Ok(Json(adapter.lookup(&caller, &ids).await?))
}

fn record_id(record: &JsonMap, adapter: &Arc<dyn ModelAdapter>) -> Option<i64> {
    record.get(adapter.meta().primary_key().name).and_then(serde_json::Value::as_i64)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BulkTarget {
    id: serde_json::Value,
    etag: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BulkUpdateBody {
    items: Vec<BulkTarget>,
    changes: JsonMap,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BulkDeleteBody {
    items: Vec<BulkTarget>,
}

fn bulk_targets(items: Vec<BulkTarget>) -> Result<Vec<(String, String)>, ApiError> {
    if items.is_empty() || items.len() > MAX_BULK_ITEMS {
        return Err(ApiError::BadRequest(format!(
            "Bulk requests must contain between 1 and {MAX_BULK_ITEMS} records."
        )));
    }
    let mut seen = BTreeSet::new();
    let mut targets = Vec::with_capacity(items.len());
    for item in items {
        let id = match item.id {
            serde_json::Value::String(value) => value,
            serde_json::Value::Number(value) => value.to_string(),
            _ => return Err(ApiError::BadRequest("Bulk record ids must be strings or integers.".into())),
        };
        if id.is_empty() || id.chars().count() > 200 || !seen.insert(id.clone()) {
            return Err(ApiError::BadRequest("Bulk record ids must be non-empty and unique.".into()));
        }
        let etag = item
            .etag
            .strip_prefix('"')
            .and_then(|tag| tag.strip_suffix('"'))
            .filter(|tag| tag.len() == 32 && tag.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| ApiError::BadRequest("Every bulk record needs a quoted strong ETag.".into()))?;
        targets.push((id, etag.to_owned()));
    }
    Ok(targets)
}

/// Split a create body into the parent's own fields and the nested child arrays
/// declared with `#[admin(nested = "...")]`, in declaration order.
///
/// A nested key must hold a JSON array of at most [`MAX_BULK_ITEMS`] objects;
/// anything else is a validation error under the child's slug. Keys that are
/// neither a parent field nor a declared nested relation stay in the parent
/// payload, where the adapter's validation rejects them as unknown fields:
/// nested writes are only ever the declared ones, never implicit.
/// Child slugs paired with the objects supplied for them, in declaration order.
type NestedChildren = Vec<(&'static str, Vec<JsonMap>)>;

fn split_nested(meta: &ModelMeta, mut payload: JsonMap) -> Result<(JsonMap, NestedChildren), ApiError> {
    if meta.nested.is_empty() {
        return Ok((payload, Vec::new()));
    }
    let mut errors = ValidationErrors::new();
    let mut nested: NestedChildren = Vec::new();
    for &child_slug in meta.nested {
        let Some(value) = payload.remove(child_slug) else { continue };
        let Value::Array(items) = value else {
            errors.add(child_slug, "Nested records must be supplied as a JSON array of objects.");
            continue;
        };
        if items.len() > MAX_BULK_ITEMS {
            errors.add(child_slug, format!("At most {MAX_BULK_ITEMS} nested records are allowed."));
            continue;
        }
        let mut objects = Vec::with_capacity(items.len());
        let mut malformed = false;
        for item in items {
            match item {
                Value::Object(map) => objects.push(map.clone()),
                _ => malformed = true,
            }
        }
        if malformed {
            errors.add(child_slug, "Nested records must be supplied as a JSON array of objects.");
            continue;
        }
        nested.push((child_slug, objects));
    }
    errors.into_result().map_err(ApiError::Validation)?;
    // Whatever remains is the parent's own payload; keys that are neither parent
    // fields nor declared nested relations are still in it and the adapter's
    // validation rejects them as unknown fields.
    Ok((payload, nested))
}

async fn create_record(
    State(state): State<AdminState>,
    auth: Authed,
    Path(slug): Path<String>,
    ApiJson(payload): ApiJson<JsonMap>,
) -> Result<Response, ApiError> {
    let adapter = model(&state, &auth, &slug, Action::Add)?;
    let meta = adapter.meta();
    let (parent_payload, nested) = split_nested(meta, payload)?;
    // Each nested child passes the same permission guard as any other write:
    // unknown or unviewable model -> 404, viewable but no Add -> 403.
    let children: Vec<_> = nested
        .iter()
        .map(|(child_slug, _)| model(&state, &auth, child_slug, Action::Add))
        .collect::<Result<Vec<_>, _>>()?;
    let txn = state.db.begin().await.map_err(account_db_error)?;
    let created = adapter.create_in(&auth.row_caller(), &txn, parent_payload).await?;
    let id = record_id(&created, adapter);
    let detail = json!({ "after": audit::clip_record(&created) });
    audit::try_record(&txn, actor(&auth.user), "create", Some(&slug), id, Some(detail))
        .await
        .map_err(account_db_error)?;
    // Children are created in the same transaction, one audit entry per row. The
    // parent's primary key is injected into the child's foreign-key field,
    // overwriting anything the client supplied: the server is the authority.
    let parent_pk = created.get(meta.primary_key().name);
    for ((child_slug, objects), child_adapter) in nested.into_iter().zip(children) {
        let fk_names: Vec<&str> = child_adapter
            .meta()
            .fields
            .iter()
            .filter(|f| f.foreign_key.as_ref().is_some_and(|fk| fk.model == slug))
            .map(|f| f.name)
            .collect();
        if fk_names.is_empty() {
            tracing::error!(parent = %slug, child = %child_slug, "a nested write is declared but the child model has no foreign key to the parent");
            return Err(ApiError::Internal);
        }
        for object in objects {
            let mut child_payload = object;
            for name in &fk_names {
                child_payload.insert((*name).to_owned(), parent_pk.cloned().unwrap_or(Value::Null));
            }
            let child_record = child_adapter.create_in(&auth.row_caller(), &txn, child_payload).await?;
            let child_id = record_id(&child_record, child_adapter);
            let detail = json!({ "after": audit::clip_record(&child_record) });
            audit::try_record(&txn, actor(&auth.user), "create", Some(child_slug), child_id, Some(detail))
                .await
                .map_err(account_db_error)?;
        }
    }
    txn.commit().await.map_err(account_db_error)?;
    Ok(record_response(StatusCode::CREATED, created))
}

async fn get_record(
    State(state): State<AdminState>,
    auth: Authed,
    Path((slug, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let record = model(&state, &auth, &slug, Action::View)?.get(&auth.row_caller(), &id).await?;
    let tag = quoted_etag(&record);
    if caravel_http::if_none_match(&headers, &tag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        set_header(&mut response, header::ETAG, &tag);
        return Ok(response);
    }
    Ok(record_response(StatusCode::OK, record))
}

async fn replace_record(
    state: State<AdminState>,
    auth: Authed,
    path: Path<(String, String)>,
    headers: HeaderMap,
    payload: ApiJson<JsonMap>,
) -> Result<Response, ApiError> {
    update_record(state, auth, path, headers, payload, false).await
}

async fn patch_record(
    state: State<AdminState>,
    auth: Authed,
    path: Path<(String, String)>,
    headers: HeaderMap,
    payload: ApiJson<JsonMap>,
) -> Result<Response, ApiError> {
    update_record(state, auth, path, headers, payload, true).await
}

async fn update_record(
    State(state): State<AdminState>,
    auth: Authed,
    Path((slug, id)): Path<(String, String)>,
    headers: HeaderMap,
    ApiJson(payload): ApiJson<JsonMap>,
    partial: bool,
) -> Result<Response, ApiError> {
    let adapter = model(&state, &auth, &slug, Action::Change)?;
    let expected = if_match(&headers)?;
    let caller = auth.row_caller();
    // Read the "before" image for the audit diff. The write below is conditional on
    // `expected`, so if this read differs from it we stop here rather than log a
    // diff that would not describe the actual change.
    let before = adapter.get(&caller, &id).await?;
    if caravel_core::etag(&before) != expected {
        return Err(ApiError::PreconditionFailed);
    }
    let txn = state.db.begin().await.map_err(account_db_error)?;
    let after = adapter.update_in(&caller, &txn, &id, payload, partial, Some(&expected)).await?;
    if after == before {
        return Ok(record_response(StatusCode::OK, after));
    }
    let detail = json!({ "changes": audit::diff(&before, &after) });
    audit::try_record(&txn, actor(&auth.user), "update", Some(&slug), id.parse().ok(), Some(detail))
        .await
        .map_err(account_db_error)?;
    txn.commit().await.map_err(account_db_error)?;
    Ok(record_response(StatusCode::OK, after))
}

async fn delete_record(
    State(state): State<AdminState>,
    auth: Authed,
    Path((slug, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let adapter = model(&state, &auth, &slug, Action::Delete)?;
    let expected = if_match(&headers)?;
    let caller = auth.row_caller();
    let before = adapter.get(&caller, &id).await?;
    if caravel_core::etag(&before) != expected {
        return Err(ApiError::PreconditionFailed);
    }
    let txn = state.db.begin().await.map_err(account_db_error)?;
    adapter.delete_in(&caller, &txn, &id, Some(&expected)).await?;
    let detail = json!({ "before": audit::clip_record(&before) });
    audit::try_record(&txn, actor(&auth.user), "delete", Some(&slug), id.parse().ok(), Some(detail))
        .await
        .map_err(account_db_error)?;
    txn.commit().await.map_err(account_db_error)?;
    crate::files::discard_files(&state, adapter.meta(), &[before]).await;
    Ok(StatusCode::NO_CONTENT)
}

/// One record of a bulk update: the write, conditional on the record still being `before`, and its audit row
/// if anything changed. Returns the record as it now is and whether it changed.
pub(crate) async fn bulk_update_one(
    adapter: &Arc<dyn ModelAdapter>,
    auth: &Authed,
    slug: &str,
    txn: &DatabaseTransaction,
    id: &str,
    before: &JsonMap,
    changes: JsonMap,
) -> Result<(JsonMap, bool), ApiError> {
    let expected = caravel_core::etag(before);
    let after = adapter.update_in(&auth.row_caller(), txn, id, changes, true, Some(&expected)).await?;
    if after == *before {
        return Ok((after, false));
    }
    let detail = json!({ "bulk": true, "changes": audit::diff(before, &after) });
    audit::try_record(txn, actor(&auth.user), "update", Some(slug), record_id(&after, adapter), Some(detail))
        .await
        .map_err(account_db_error)?;
    Ok((after, true))
}

/// As [`bulk_update_one`], for deletion.
pub(crate) async fn bulk_delete_one(
    adapter: &Arc<dyn ModelAdapter>,
    auth: &Authed,
    slug: &str,
    txn: &DatabaseTransaction,
    id: &str,
    before: &JsonMap,
) -> Result<(), ApiError> {
    adapter.delete_in(&auth.row_caller(), txn, id, Some(&caravel_core::etag(before))).await?;
    let detail = json!({ "bulk": true, "before": audit::clip_record(before) });
    audit::try_record(txn, actor(&auth.user), "delete", Some(slug), record_id(before, adapter), Some(detail))
        .await
        .map_err(account_db_error)
}

async fn bulk_update_records(
    State(state): State<AdminState>,
    auth: Authed,
    Path(slug): Path<String>,
    ApiJson(body): ApiJson<BulkUpdateBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let adapter = model(&state, &auth, &slug, Action::Change)?;
    let targets = bulk_targets(body.items)?;
    if body.changes.is_empty() {
        return Err(ApiError::BadRequest("Bulk update changes must not be empty.".into()));
    }
    let caller = auth.row_caller();
    let txn = state.db.begin().await.map_err(account_db_error)?;
    let mut records = Vec::with_capacity(targets.len());
    let mut updated = 0_usize;
    for (id, expected) in targets {
        let before = adapter.get_in(&caller, &txn, &id).await?;
        if caravel_core::etag(&before) != expected {
            return Err(ApiError::PreconditionFailed);
        }
        let (after, changed) =
            bulk_update_one(adapter, &auth, &slug, &txn, &id, &before, body.changes.clone()).await?;
        updated += usize::from(changed);
        records.push(after);
    }
    txn.commit().await.map_err(account_db_error)?;
    Ok(Json(json!({ "updated": updated, "results": records })))
}

async fn bulk_delete_records(
    State(state): State<AdminState>,
    auth: Authed,
    Path(slug): Path<String>,
    ApiJson(body): ApiJson<BulkDeleteBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let adapter = model(&state, &auth, &slug, Action::Delete)?;
    let targets = bulk_targets(body.items)?;
    let count = targets.len();
    let mut deleted = Vec::with_capacity(count);
    let caller = auth.row_caller();
    let txn = state.db.begin().await.map_err(account_db_error)?;
    for (id, expected) in targets {
        let before = adapter.get_in(&caller, &txn, &id).await?;
        if caravel_core::etag(&before) != expected {
            return Err(ApiError::PreconditionFailed);
        }
        bulk_delete_one(adapter, &auth, &slug, &txn, &id, &before).await?;
        deleted.push(before);
    }
    txn.commit().await.map_err(account_db_error)?;
    crate::files::discard_files(&state, adapter.meta(), &deleted).await;
    Ok(Json(json!({ "deleted": count })))
}

pub(crate) fn account_db_error(error: sea_orm::DbErr) -> ApiError {
    tracing::error!(%error, "model transaction or audit failed");
    ApiError::Internal
}

// ----- OpenAPI ------------------------------------------------------------

/// The API description for the *caller*: only the models and operations their permissions allow.
async fn openapi_json(State(state): State<AdminState>, auth: Authed) -> Json<serde_json::Value> {
    let metas: Vec<&caravel_core::ModelMeta> = state.models.iter().map(|m| m.meta()).collect();
    Json(crate::openapi::document(&metas, &auth.perms, env!("CARGO_PKG_VERSION")))
}

// ----- audit log (superusers only) ------------------------------------------

async fn audit_log(
    State(state): State<AdminState>,
    auth: Authed,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !auth.perms.is_superuser() {
        return Err(ApiError::Forbidden("Only superusers can read the audit log."));
    }
    let q = audit::Query::parse(pairs).map_err(ApiError::BadRequest)?;
    let (rows, total) = audit::list(&state.db, &q)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "audit log query failed");
            ApiError::Internal
        })?
        .ok_or_else(|| ApiError::BadRequest("page out of range".into()))?;
    let entries: Vec<_> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id, "at": r.at, "username": r.username, "event": r.event,
                "model": r.model_slug, "record_id": r.record_id,
                "detail": r.detail.and_then(|d| serde_json::from_str::<serde_json::Value>(&d).ok()),
            })
        })
        .collect();
    Ok(Json(json!({ "results": entries, "total": total, "page": q.page, "per_page": q.per_page })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
    }

    #[test]
    fn parses_query() {
        let q = parse_list_query(p(&[
            ("page", "2"),
            ("per_page", "10"),
            ("sort", "-title"),
            ("q", "hi"),
            ("filter.published", "true"),
            ("filter.published", "false"),
            ("filter.id__gte", "10"),
        ]))
        .unwrap();
        assert_eq!((q.page, q.per_page), (2, 10));
        assert_eq!(q.sort, Some(("title".into(), SortDirection::Desc)));
        assert_eq!(q.search.as_deref(), Some("hi"));
        assert_eq!(
            q.filters,
            vec![
                Filter {
                    field: "published".into(),
                    operator: FilterOperator::Exact,
                    values: vec!["true".into(), "false".into()],
                },
                Filter { field: "id".into(), operator: FilterOperator::Gte, values: vec!["10".into()] },
            ]
        );
    }

    #[test]
    fn rejects_unknown_and_malformed() {
        assert!(parse_list_query(p(&[("evil", "1")])).is_err());
        assert!(parse_list_query(p(&[("page", "-1")])).is_err());
        assert!(parse_list_query(p(&[("per_page", "abc")])).is_err());
        assert!(parse_list_query(p(&[("filter.id__gte", "1"), ("filter.id__gte", "2")])).is_err());
    }
}
