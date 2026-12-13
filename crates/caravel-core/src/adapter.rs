use async_trait::async_trait;
use sea_orm::DatabaseTransaction;
use serde::Serialize;

use crate::{AdapterError, JsonMap, ListQuery, ModelMeta};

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
#[async_trait]
pub trait ModelAdapter: Send + Sync {
    fn meta(&self) -> &'static ModelMeta;
    /// Physical database table owned by this model.
    fn table_name(&self) -> String;
    async fn list(&self, query: &ListQuery) -> Result<Page, AdapterError>;
    /// Export the records matching `query`: the same allowlisted filters, sort
    /// and search as [`list`](ModelAdapter::list), without pagination.
    ///
    /// Implementations must validate the query against the model's allowlists
    /// and return at most `max` records in a deterministic order (the query's
    /// sort, tie-broken on the primary key). [`Export::truncated`] reports
    /// whether the query matched more records than the cap allowed.
    async fn export(&self, query: &ListQuery, max: u64) -> Result<Export, AdapterError>;
    async fn get(&self, id: &str) -> Result<Record, AdapterError>;
    /// Read on a caller-owned transaction, used by atomic bulk mutations.
    async fn get_in(&self, txn: &DatabaseTransaction, id: &str) -> Result<Record, AdapterError>;
    /// Fetch a bounded set of records by primary key for permission-checked admin relation display.
    async fn lookup(&self, ids: &[String]) -> Result<Vec<Record>, AdapterError> {
        let mut records = Vec::new();
        for id in ids {
            match self.get(id).await {
                Ok(record) => records.push(record),
                Err(AdapterError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(records)
    }
    async fn create(&self, payload: JsonMap) -> Result<Record, AdapterError>;
    /// Execute on a caller-owned transaction so the mutation and audit insert commit together.
    async fn create_in(&self, txn: &DatabaseTransaction, payload: JsonMap) -> Result<Record, AdapterError>;
    /// `partial == false` is a full replacement (all required fields needed).
    ///
    /// `expected_etag` is the [`crate::etag`] of the record as the caller last
    /// saw it. `Some` makes the write conditional and atomic: if the stored row
    /// differs, nothing is written and [`AdapterError::Conflict`] is returned.
    /// `None` is an unconditional write (library use; the HTTP API always
    /// requires a precondition).
    async fn update(
        &self,
        id: &str,
        payload: JsonMap,
        partial: bool,
        expected_etag: Option<&str>,
    ) -> Result<Record, AdapterError>;
    async fn update_in(
        &self,
        txn: &DatabaseTransaction,
        id: &str,
        payload: JsonMap,
        partial: bool,
        expected_etag: Option<&str>,
    ) -> Result<Record, AdapterError>;
    /// Conditional on `expected_etag` exactly like [`ModelAdapter::update`].
    async fn delete(&self, id: &str, expected_etag: Option<&str>) -> Result<(), AdapterError>;
    async fn delete_in(
        &self,
        txn: &DatabaseTransaction,
        id: &str,
        expected_etag: Option<&str>,
    ) -> Result<(), AdapterError>;
}
