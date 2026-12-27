//! Core types shared by every Caravel crate.
//!
//! This crate has no dependency on HTTP, the database or any other framework
//! crate. It defines:
//!
//! * static model metadata ([`ModelMeta`], [`FieldMeta`]),
//! * server-side payload validation ([`validate_payload`]),
//! * list-query allowlisting ([`ListQuery`]),
//! * the object-safe, type-erased CRUD trait ([`ModelAdapter`]),
//! * row-level permission hooks ([`RowPolicy`], ADR-0020),
//! * the email API ([`mail`]); its SMTP backend needs the `smtp` cargo feature,
//! * typed application settings from a file and the environment ([`settings`]).

mod adapter;
mod count_cache;
mod error;
mod etag;
pub mod mail;
mod meta;
mod query;
mod row_policy;
pub mod settings;
mod validate;

pub use adapter::{
    Export, ExportStream, MAX_BULK_ITEMS, MAX_EXPORT_ROWS, ModelAdapter, Page, Record, RecordStream,
};
pub use count_cache::{
    CountCache, DEFAULT_COUNT_CAPACITY, DEFAULT_COUNT_TTL, caller_identity_key, count_key,
};
pub use error::{AdapterError, ValidationErrors};
pub use etag::etag;
pub use meta::{ChoiceMeta, FieldKind, FieldMeta, ForeignKeyMeta, ModelMeta};
pub use query::{
    DEFAULT_PER_PAGE, Filter, FilterOperator, ListQuery, MAX_PER_PAGE, SortDirection, supports_range,
};
pub use row_policy::{RowCaller, RowOp, RowPolicy, apply_create_policy};
pub use validate::{PayloadMode, validate_payload, validate_record};

/// JSON object used for record payloads.
pub type JsonMap = serde_json::Map<String, serde_json::Value>;
