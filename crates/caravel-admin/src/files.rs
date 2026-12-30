//! Upload, download and removal of a record's files: `/models/{slug}/records/{id}/files/{field}` (ADR-0028).
//!
//! The same rules as for the record itself: the `model()` guard, the row policy, `If-Match` and an audit entry for
//! writes. The bytes go to the site's [`Storage`]; the record only holds the key.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use axum::routing::get;
use caravel_core::{FieldMeta, JsonMap, ModelMeta};
use caravel_http::media::{
    MAX_FILE_BYTES, MULTIPART_OVERHEAD_BYTES, MediaKey, Storage, Upload, Visibility, discard, files_of,
    key_of, serve,
};
use caravel_http::{ApiError, UploadRoutes};
use sea_orm::TransactionTrait;
use serde_json::json;

use crate::api::{account_db_error, actor, if_match, model, record_response};
use crate::audit;
use crate::permissions::Action;
use crate::session::Authed;
use crate::site::AdminState;

const ROUTE: &str = "/models/{slug}/records/{id}/files/{field}";

pub(crate) fn router() -> Router<AdminState> {
    Router::new().route(ROUTE, get(download).put(upload).delete(remove))
}

/// Each upload is bounded by its field; this is the most any field may take.
pub(crate) fn upload_routes() -> UploadRoutes {
    let limit = MAX_FILE_BYTES + MULTIPART_OVERHEAD_BYTES;
    UploadRoutes::new().allow(Method::PUT, &format!("/admin/api{ROUTE}"), limit)
}

fn storage(state: &AdminState) -> Result<&dyn Storage, ApiError> {
    state.media.as_deref().ok_or(ApiError::NotFound)
}

fn file_field(meta: &'static ModelMeta, name: &str) -> Result<&'static FieldMeta, ApiError> {
    meta.fields.iter().find(|f| f.name == name && f.kind.is_file()).ok_or(ApiError::NotFound)
}

fn storage_error(error: std::io::Error) -> ApiError {
    tracing::error!(%error, "media storage failed");
    ApiError::Internal
}

/// Delete the files of records whose deletion is committed.
pub(crate) async fn discard_files(state: &AdminState, meta: &ModelMeta, deleted: &[JsonMap]) {
    if let Some(storage) = &state.media {
        let keys: Vec<_> = deleted.iter().flat_map(|r| files_of(meta, r)).collect();
        discard(&**storage, keys).await;
    }
}

type Target = Path<(String, String, String)>;

async fn download(
    State(state): State<AdminState>,
    auth: Authed,
    Path((slug, id, field)): Target,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let adapter = model(&state, &auth, &slug, Action::View)?;
    let field = file_field(adapter.meta(), &field)?;
    let record = adapter.get(&auth.row_caller(), &id).await?;
    let key = key_of(&record, field.name).ok_or(ApiError::NotFound)?;
    let served = serve(storage(&state)?, &key, &headers, Visibility::Private).await.map_err(storage_error)?;
    served.ok_or_else(|| {
        tracing::error!(%key, "a media file is missing from the storage");
        ApiError::NotFound
    })
}

async fn upload(
    State(state): State<AdminState>,
    auth: Authed,
    Path((slug, id, field)): Target,
    req: Request,
) -> Result<Response, ApiError> {
    let adapter = model(&state, &auth, &slug, Action::Change)?;
    let field = file_field(adapter.meta(), &field)?;
    let expected = if_match(req.headers())?;
    let before = adapter.get(&auth.row_caller(), &id).await?;
    if caravel_core::etag(&before) != expected {
        return Err(ApiError::PreconditionFailed);
    }
    // Only now is the body read.
    let received = Upload::read(req, field.max_bytes.unwrap_or(0)).await?;
    let (key, content) = received.check(adapter.meta(), field)?;
    let storage = storage(&state)?;
    storage.put(&key, content).await.map_err(storage_error)?;
    let result = replace(&state, &auth, &slug, &id, field, &before, Some(&key)).await;
    if result.is_err() {
        discard(storage, Some(key)).await;
    }
    result
}

async fn remove(
    State(state): State<AdminState>,
    auth: Authed,
    Path((slug, id, field)): Target,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let adapter = model(&state, &auth, &slug, Action::Change)?;
    let field = file_field(adapter.meta(), &field)?;
    let expected = if_match(&headers)?;
    let before = adapter.get(&auth.row_caller(), &id).await?;
    if caravel_core::etag(&before) != expected {
        return Err(ApiError::PreconditionFailed);
    }
    replace(&state, &auth, &slug, &id, field, &before, None).await
}

/// Point the record at `key`, conditional on it still being `before`; then delete the file it had.
async fn replace(
    state: &AdminState,
    auth: &Authed,
    slug: &str,
    id: &str,
    field: &FieldMeta,
    before: &JsonMap,
    key: Option<&MediaKey>,
) -> Result<Response, ApiError> {
    let adapter = model(state, auth, slug, Action::Change)?;
    let txn = state.db.begin().await.map_err(account_db_error)?;
    let expected = caravel_core::etag(before);
    let key = key.map(MediaKey::as_str);
    let after = adapter.set_file_in(&auth.row_caller(), &txn, id, field.name, key, Some(&expected)).await?;
    if after != *before {
        let detail = json!({ "changes": audit::diff(before, &after) });
        audit::try_record(&txn, actor(&auth.user), "update", Some(slug), id.parse().ok(), Some(detail))
            .await
            .map_err(account_db_error)?;
        txn.commit().await.map_err(account_db_error)?;
        discard(storage(state)?, key_of(before, field.name)).await;
    }
    Ok(record_response(StatusCode::OK, after))
}
