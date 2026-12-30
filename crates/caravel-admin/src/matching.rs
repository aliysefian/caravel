//! Bulk operations on every record matching a list query: `/models/{slug}/records/bulk/matching`.
//!
//! The set is a resource of its own. It is named by the list endpoint's filters and search in the query
//! string, evaluated here on every request, and it has an `ETag` made of the ETags of its records. `GET`
//! returns the number of records and that ETag; `PATCH` and `DELETE` require it back in `If-Match`. A record
//! that was edited, added to or removed from the set in between changes the ETag, so the write is a 412 and
//! nothing happens: what is written is exactly what was counted and confirmed.
//!
//! A set of more than [`MAX_BULK_ITEMS`] records is refused as a whole, never truncated.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use caravel_core::{AdapterError, JsonMap, MAX_BULK_ITEMS, ModelAdapter, Record};
use caravel_http::{ApiError, ApiJson};
use sea_orm::{DatabaseTransaction, TransactionTrait};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{self, account_db_error, bulk_delete_one, bulk_update_one, if_match, set_header};
use crate::permissions::Action;
use crate::session::Authed;
use crate::site::AdminState;

pub(crate) fn router() -> Router<AdminState> {
    Router::new().route("/models/{slug}/records/bulk/matching", get(count).patch(update).delete(delete))
}

/// The model, for a caller who may do `action` **and** view it. The other write endpoints do not ask for the
/// view grant, but filters and search answer questions about the records' contents.
fn viewable<'a>(
    state: &'a AdminState,
    auth: &Authed,
    slug: &str,
    action: Action,
) -> Result<&'a Arc<dyn ModelAdapter>, ApiError> {
    api::model(state, auth, slug, Action::View)?;
    api::model(state, auth, slug, action)
}

/// Every record the query matches for this caller, row policy included, in primary-key order.
async fn matching(
    adapter: &Arc<dyn ModelAdapter>,
    auth: &Authed,
    pairs: Vec<(String, String)>,
) -> Result<Vec<Record>, ApiError> {
    if let Some((name, _)) = pairs.iter().find(|(name, _)| matches!(&**name, "page" | "per_page" | "sort")) {
        return Err(ApiError::BadRequest(format!("{name} does not apply: the operation covers every match")));
    }
    if pairs.iter().filter(|(name, _)| name == "q").count() > 1 {
        return Err(ApiError::BadRequest("q may be supplied only once".into()));
    }
    let query = api::parse_list_query(pairs)?;
    let found = adapter.export(&auth.row_caller(), &query, MAX_BULK_ITEMS as u64).await?;
    if found.truncated || found.records.len() > MAX_BULK_ITEMS {
        return Err(ApiError::BadRequest(format!(
            "More than {MAX_BULK_ITEMS} records match. Narrow the search or filters: a bulk operation covers \
             at most {MAX_BULK_ITEMS} records."
        )));
    }
    Ok(found.records)
}

/// Changes whenever a record enters or leaves the set, or any field of a record in it changes.
fn set_etag(records: &[Record]) -> String {
    let tags = records.iter().map(|record| Value::String(caravel_core::etag(record))).collect();
    caravel_core::etag(&JsonMap::from_iter([("records".to_owned(), Value::Array(tags))]))
}

/// The set to write to: the one the caller confirmed, or 412.
async fn confirmed(
    adapter: &Arc<dyn ModelAdapter>,
    auth: &Authed,
    pairs: Vec<(String, String)>,
    expected: &str,
) -> Result<Vec<(String, Record)>, ApiError> {
    let records = matching(adapter, auth, pairs).await?;
    if set_etag(&records) != expected {
        return Err(ApiError::PreconditionFailed);
    }
    if records.is_empty() {
        return Err(ApiError::BadRequest("No records match.".into()));
    }
    let key = adapter.meta().primary_key().name;
    records
        .into_iter()
        .map(|record| {
            let id = match record.get(key) {
                Some(Value::String(id)) => id.clone(),
                Some(Value::Number(id)) => id.to_string(),
                _ => return Err(ApiError::Internal),
            };
            Ok((id, record))
        })
        .collect()
}

/// A record of the set that is gone by the time it is written was deleted in between: the set changed. One
/// that can still be read is closed to this caller by the row policy, which stays a 404 as elsewhere.
async fn set_changed(
    error: ApiError,
    adapter: &Arc<dyn ModelAdapter>,
    auth: &Authed,
    txn: &DatabaseTransaction,
    id: &str,
) -> ApiError {
    if matches!(error, ApiError::NotFound)
        && matches!(adapter.get_in(&auth.row_caller(), txn, id).await, Err(AdapterError::NotFound))
    {
        return ApiError::PreconditionFailed;
    }
    error
}

async fn count(
    State(state): State<AdminState>,
    auth: Authed,
    Path(slug): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let records = matching(api::model(&state, &auth, &slug, Action::View)?, &auth, pairs).await?;
    let mut res = (StatusCode::OK, Json(json!({ "count": records.len() }))).into_response();
    set_header(&mut res, header::ETAG, &format!("\"{}\"", set_etag(&records)));
    Ok(res)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateBody {
    changes: JsonMap,
}

async fn update(
    State(state): State<AdminState>,
    auth: Authed,
    Path(slug): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<UpdateBody>,
) -> Result<Json<Value>, ApiError> {
    let adapter = viewable(&state, &auth, &slug, Action::Change)?;
    let expected = if_match(&headers)?;
    if body.changes.is_empty() {
        return Err(ApiError::BadRequest("Bulk update changes must not be empty.".into()));
    }
    // Read before the transaction, as single updates do. Every write below is conditional on the record read
    // here, so a change in between still ends in a 412.
    let records = confirmed(adapter, &auth, pairs, &expected).await?;
    let txn = state.db.begin().await.map_err(account_db_error)?;
    let mut results = Vec::with_capacity(records.len());
    let mut updated = 0_usize;
    for (id, before) in records {
        match bulk_update_one(adapter, &auth, &slug, &txn, &id, &before, body.changes.clone()).await {
            Ok((after, changed)) => {
                updated += usize::from(changed);
                results.push(after);
            }
            Err(error) => return Err(set_changed(error, adapter, &auth, &txn, &id).await),
        }
    }
    txn.commit().await.map_err(account_db_error)?;
    Ok(Json(json!({ "updated": updated, "results": results })))
}

async fn delete(
    State(state): State<AdminState>,
    auth: Authed,
    Path(slug): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let adapter = viewable(&state, &auth, &slug, Action::Delete)?;
    let expected = if_match(&headers)?;
    let records = confirmed(adapter, &auth, pairs, &expected).await?;
    let mut deleted = Vec::with_capacity(records.len());
    let txn = state.db.begin().await.map_err(account_db_error)?;
    for (id, before) in records {
        if let Err(error) = bulk_delete_one(adapter, &auth, &slug, &txn, &id, &before).await {
            return Err(set_changed(error, adapter, &auth, &txn, &id).await);
        }
        deleted.push(before);
    }
    txn.commit().await.map_err(account_db_error)?;
    crate::files::discard_files(&state, adapter.meta(), &deleted).await;
    Ok(Json(json!({ "deleted": deleted.len() })))
}
