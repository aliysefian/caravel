use async_trait::async_trait;
use serde::Serialize;

use crate::{AdapterError, JsonMap, ListQuery, ModelMeta};

/// A record rendered as a JSON object keyed by field name.
pub type Record = JsonMap;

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
    async fn list(&self, query: &ListQuery) -> Result<Page, AdapterError>;
    async fn get(&self, id: i64) -> Result<Record, AdapterError>;
    async fn create(&self, payload: JsonMap) -> Result<Record, AdapterError>;
    /// `partial == false` is a full replacement (all required fields needed).
    ///
    /// `expected_etag` is the [`crate::etag`] of the record as the caller last
    /// saw it. `Some` makes the write conditional and atomic: if the stored row
    /// differs, nothing is written and [`AdapterError::Conflict`] is returned.
    /// `None` is an unconditional write (library use; the HTTP API always
    /// requires a precondition).
    async fn update(
        &self,
        id: i64,
        payload: JsonMap,
        partial: bool,
        expected_etag: Option<&str>,
    ) -> Result<Record, AdapterError>;
    /// Conditional on `expected_etag` exactly like [`ModelAdapter::update`].
    async fn delete(&self, id: i64, expected_etag: Option<&str>) -> Result<(), AdapterError>;
}
