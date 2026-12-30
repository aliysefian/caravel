use async_trait::async_trait;
use sea_orm::DatabaseTransaction;
use serde::Serialize;

use crate::{AdapterError, JsonMap, ListQuery, ModelMeta, RowCaller};

/// Maximum records accepted by one bulk mutation request.
pub const MAX_BULK_ITEMS: usize = 100;

/// Default maximum records one export may return. Bounds memory and response
/// size; an export that matches more reports [`Export::truncated`].
pub const MAX_EXPORT_ROWS: u64 = 10_000;

/// A record rendered as a JSON object keyed by field name.
pub type Record = JsonMap;

/// A bounded export result: at most `max` records in the query's deterministic
/// order, plus whether the query matched more records than the cap allowed.
#[derive(Debug, Clone)]
pub struct Export {
    pub records: Vec<Record>,
    pub truncated: bool,
}

/// The record stream yielded by [`ModelAdapter::export_stream`]: records are
/// pulled one at a time as the response body drains, so the server never
/// materialises the whole export (M6-06). `Send` so a multi-threaded runtime
/// can drive the body; `'static` because implementations own whatever they
/// stream (a database stream owns its connection until it is dropped or the
/// client disconnects).
pub type RecordStream = futures_core::stream::BoxStream<'static, Result<Record, AdapterError>>;

/// Turn an owned [`Vec`] of records into a [`RecordStream`] (default
/// [`ModelAdapter::export_stream`] behaviour; useful for custom adapters).
pub fn stream_records(records: Vec<Record>) -> RecordStream {
    Box::pin(VecRecords { iter: records.into_iter() })
}

/// The result of [`ModelAdapter::export_stream`]: the records themselves plus
/// the truncation decision. The decision is part of the return value (not a
/// side channel) because HTTP response headers precede the body: callers can
/// set a truncation header before the first record is yielded (M6-06).
pub struct ExportStream {
    /// At most `max` records, in the query's deterministic order.
    pub records: RecordStream,
    /// Whether the query matched more records than the cap allowed.
    pub truncated: bool,
}

impl std::fmt::Debug for ExportStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The record stream is an opaque boxed stream; only the decision is meaningful here.
        f.debug_struct("ExportStream").field("truncated", &self.truncated).finish_non_exhaustive()
    }
}

struct VecRecords {
    iter: std::vec::IntoIter<Record>,
}

impl futures_core::Stream for VecRecords {
    type Item = Result<Record, AdapterError>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        match self.get_mut().iter.next() {
            Some(record) => std::task::Poll::Ready(Some(Ok(record))),
            None => std::task::Poll::Ready(None),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Page {
    pub results: Vec<Record>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
}

/// Type-erased CRUD for one model. The ORM crate implements it generically over
/// typed SeaORM entities; the admin stores `Arc<dyn ModelAdapter>`.
///
/// Implementations must validate payloads and list queries themselves; callers
/// are not trusted to have done so.
///
/// Row-level policies (ADR-0020): the methods that touch existing rows take the
/// [`RowCaller`] the call is on behalf of; implementations apply the model's
/// row policy so that a row the policy hides is indistinguishable from a
/// missing one (404, never 403). [`create`](ModelAdapter::create) takes the
/// caller too: a row that does not exist yet has no row to hide, but the policy's
/// [`on_create`](crate::RowPolicy::on_create) hook may derive or reject values
/// from it (for example forcing `owner_id` to the caller).
#[async_trait]
pub trait ModelAdapter: Send + Sync {
    fn meta(&self) -> &'static ModelMeta;
    /// Physical database table owned by this model.
    fn table_name(&self) -> String;
    async fn list(&self, caller: &RowCaller, query: &ListQuery) -> Result<Page, AdapterError>;
    /// Export the records matching `query`: the same allowlisted filters, sort
    /// and search as [`list`](ModelAdapter::list), without pagination.
    ///
    /// Implementations must validate the query against the model's allowlists
    /// and return at most `max` records in a deterministic order (the query's
    /// sort, tie-broken on the primary key). [`Export::truncated`] reports
    /// whether the query matched more records than the cap allowed.
    async fn export(&self, caller: &RowCaller, query: &ListQuery, max: u64) -> Result<Export, AdapterError>;
    /// Streaming counterpart of [`export`](ModelAdapter::export): yields at most
    /// `max` records in the same deterministic order without materialising them
    /// first (M6-06). The truncation decision is part of the returned
    /// [`ExportStream`], made before the first record is yielded, so callers
    /// can still set a truncation response header; implementations that cannot
    /// stream cheaply fall back to [`export`](ModelAdapter::export) via the
    /// default body.
    ///
    /// A database-backed stream owns one connection until it is dropped or fully
    /// consumed: a client that abandons the body releases it, but a slow client
    /// holds a pool slot. Export endpoints therefore stream the body with a hard
    /// row cap and never hold the connection longer than the cap allows.
    async fn export_stream(
        &self,
        caller: &RowCaller,
        query: &ListQuery,
        max: u64,
    ) -> Result<ExportStream, AdapterError> {
        let export = self.export(caller, query, max).await?;
        Ok(ExportStream { records: stream_records(export.records), truncated: export.truncated })
    }
    async fn get(&self, caller: &RowCaller, id: &str) -> Result<Record, AdapterError>;
    /// Read on a caller-owned transaction, used by atomic bulk mutations.
    async fn get_in(
        &self,
        caller: &RowCaller,
        txn: &DatabaseTransaction,
        id: &str,
    ) -> Result<Record, AdapterError>;
    /// Fetch a bounded set of records by primary key for permission-checked admin relation display.
    async fn lookup(&self, caller: &RowCaller, ids: &[String]) -> Result<Vec<Record>, AdapterError> {
        let mut records = Vec::new();
        for id in ids {
            match self.get(caller, id).await {
                Ok(record) => records.push(record),
                Err(AdapterError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(records)
    }
    async fn create(&self, caller: &RowCaller, payload: JsonMap) -> Result<Record, AdapterError>;
    /// Execute on a caller-owned transaction so the mutation and audit insert commit together.
    async fn create_in(
        &self,
        caller: &RowCaller,
        txn: &DatabaseTransaction,
        payload: JsonMap,
    ) -> Result<Record, AdapterError>;
    /// `partial == false` is a full replacement (all required fields needed).
    ///
    /// `expected_etag` is the [`crate::etag`] of the record as the caller last
    /// saw it. `Some` makes the write conditional and atomic: if the stored row
    /// differs, nothing is written and [`AdapterError::Conflict`] is returned.
    /// `None` is an unconditional write (library use; the HTTP API always
    /// requires a precondition).
    async fn update(
        &self,
        caller: &RowCaller,
        id: &str,
        payload: JsonMap,
        partial: bool,
        expected_etag: Option<&str>,
    ) -> Result<Record, AdapterError>;
    async fn update_in(
        &self,
        caller: &RowCaller,
        txn: &DatabaseTransaction,
        id: &str,
        payload: JsonMap,
        partial: bool,
        expected_etag: Option<&str>,
    ) -> Result<Record, AdapterError>;
    /// Point a file or image field at another stored file (`None` clears it): the write behind the upload
    /// endpoints, which have already checked and stored the file. `field` must be one of the model's file
    /// fields; [`update`](ModelAdapter::update) never accepts them. Conditional like `update`.
    async fn set_file_in(
        &self,
        _caller: &RowCaller,
        _txn: &DatabaseTransaction,
        _id: &str,
        _field: &str,
        _key: Option<&str>,
        _expected_etag: Option<&str>,
    ) -> Result<Record, AdapterError> {
        Err(AdapterError::BadRequest("This model does not store files.".into()))
    }
    /// Conditional on `expected_etag` exactly like [`ModelAdapter::update`].
    async fn delete(
        &self,
        caller: &RowCaller,
        id: &str,
        expected_etag: Option<&str>,
    ) -> Result<(), AdapterError>;
    async fn delete_in(
        &self,
        caller: &RowCaller,
        txn: &DatabaseTransaction,
        id: &str,
        expected_etag: Option<&str>,
    ) -> Result<(), AdapterError>;
}
