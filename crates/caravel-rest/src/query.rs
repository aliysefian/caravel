//! List queries: page-number pagination, allowlisted filtering, ordering and search.
//!
//! Everything a client can name is checked against an allowlist built from the model metadata (the same
//! `sortable` / `filterable` / `searchable` flags the admin uses) and then narrowed or widened *explicitly*
//! by the resource. Names are resolved to columns only after that check, and values are always bound as
//! SQL parameters through SeaQuery. Nothing a client sends is ever interpolated into SQL.

use axum::extract::{FromRequestParts, Query};
use axum::http::request::Parts;
use caravel_core::{FieldKind, ModelMeta, SortDirection, count_key};
use caravel_orm::AdminModel;
use sea_orm::entity::prelude::{ChronoTime, Date, DateTimeUtc, Decimal, Uuid};
use sea_orm::sea_query::{Condition, Expr, ExprTrait, Func, LikeExpr};
use sea_orm::{ColumnTrait, Order, QueryFilter, QueryOrder, Select, Value};
use serde_json::{Value as Json, json};

use crate::RestError;

pub const MAX_ORDERING_KEYS: usize = 3;
pub const MAX_SEARCH_CHARS: usize = 100;
pub const MAX_FILTER_VALUE_CHARS: usize = 200;

/// The query string as ordered pairs (so duplicates are visible and can be rejected).
pub struct QueryPairs(pub Vec<(String, String)>);

impl<S: Send + Sync> FromRequestParts<S> for QueryPairs {
    type Rejection = RestError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, RestError> {
        Query::<Vec<(String, String)>>::from_request_parts(parts, state)
            .await
            .map(|Query(v)| QueryPairs(v))
            .map_err(|_| RestError::invalid("The query string is malformed."))
    }
}

// ----- pagination ---------------------------------------------------------

/// A resolved window: what the database is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRequest {
    pub page: u64,
    pub page_size: u64,
    pub offset: u64,
    pub cursor: Option<CursorRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorRequest {
    pub value: Option<String>,
    pub reverse: bool,
}

pub struct PageData {
    pub results: Vec<Json>,
    pub first: Option<String>,
    pub last: Option<String>,
    pub has_more: bool,
}

/// Pagination strategy used by page-number, limit/offset and primary-key cursor implementations.
pub trait Pagination: Send + Sync {
    fn parse(&self, params: &mut Params) -> Result<PageRequest, RestError>;
    /// Wrap a page of already-rendered items. `path` is the request path and `query` contains
    /// validated query pairs, including the original pagination parameters.
    fn envelope(
        &self,
        req: &PageRequest,
        total: u64,
        page: PageData,
        path: &str,
        query: &[(String, String)],
    ) -> Json;
    /// OpenAPI query parameters this strategy adds.
    fn openapi_parameters(&self) -> Vec<Json>;
    /// JSON Schema of the envelope, given a `$ref` to the item schema.
    fn envelope_schema(&self, item: Json) -> Json;
    /// Whether the resource's client-controlled `ordering` parameter is compatible with this strategy.
    fn supports_ordering(&self) -> bool {
        true
    }
}

/// `?page=2&page_size=25`. Both are bounded; `page_size` can never exceed `max_page_size`.
#[derive(Debug, Clone)]
pub struct PageNumberPagination {
    pub default_page_size: u64,
    pub max_page_size: u64,
}

impl Default for PageNumberPagination {
    fn default() -> Self {
        Self { default_page_size: 25, max_page_size: 100 }
    }
}

impl PageNumberPagination {
    pub fn new(default_page_size: u64, max_page_size: u64) -> Self {
        assert!(
            default_page_size >= 1 && default_page_size <= max_page_size,
            "default page size must be within 1..=max"
        );
        Self { default_page_size, max_page_size }
    }
}

impl Pagination for PageNumberPagination {
    fn parse(&self, params: &mut Params) -> Result<PageRequest, RestError> {
        let page = params.take_u64("page")?.unwrap_or(1);
        let page_size = params.take_u64("page_size")?.unwrap_or(self.default_page_size);
        if page == 0 {
            return Err(RestError::invalid("page must be 1 or greater."));
        }
        if page_size == 0 || page_size > self.max_page_size {
            return Err(RestError::invalid(format!(
                "page_size must be between 1 and {}.",
                self.max_page_size
            )));
        }
        let offset = (page - 1)
            .checked_mul(page_size)
            .filter(|o| *o <= i64::MAX as u64)
            .ok_or_else(|| RestError::invalid("page is out of range."))?;
        Ok(PageRequest { page, page_size, offset, cursor: None })
    }

    fn envelope(
        &self,
        req: &PageRequest,
        total: u64,
        page: PageData,
        path: &str,
        query: &[(String, String)],
    ) -> Json {
        let total_pages = total.div_ceil(req.page_size);
        let next_page = (req.page < total_pages).then_some(req.page + 1);
        let previous_page = (req.page > 1 && total_pages > 0).then_some(Ord::min(req.page - 1, total_pages));
        let link = |page: u64| {
            let mut serializer = form_urlencoded::Serializer::new(String::new());
            serializer.extend_pairs(
                query
                    .iter()
                    .filter(|(key, _)| key != "page")
                    .map(|(key, value)| (key.as_str(), value.as_str())),
            );
            serializer.append_pair("page", &page.to_string());
            format!("{path}?{}", serializer.finish())
        };
        json!({
            "count": total,
            "page": req.page,
            "page_size": req.page_size,
            "total_pages": total_pages,
            "next": next_page.map(link),
            "previous": previous_page.map(link),
            "next_page": next_page,
            "previous_page": previous_page,
            "results": page.results,
        })
    }

    fn openapi_parameters(&self) -> Vec<Json> {
        vec![
            query_param(
                "page",
                "1-based page number.",
                json!({"type": "integer", "minimum": 1, "default": 1}),
            ),
            query_param(
                "page_size",
                "Items per page.",
                json!({"type": "integer", "minimum": 1, "maximum": self.max_page_size, "default": self.default_page_size}),
            ),
        ]
    }

    fn envelope_schema(&self, item: Json) -> Json {
        json!({
            "type": "object",
            "required": ["count", "page", "page_size", "total_pages", "next", "previous", "next_page", "previous_page", "results"],
            "properties": {
                "count": {"type": "integer", "format": "int64", "minimum": 0, "description": "Total items matching the query, after authorization scoping."},
                "page": {"type": "integer", "format": "int64", "minimum": 1},
                "page_size": {"type": "integer", "format": "int64", "minimum": 1, "maximum": self.max_page_size},
                "total_pages": {"type": "integer", "format": "int64", "minimum": 0},
                "next": {"type": ["string", "null"], "description": "Root-relative URL of the next page, or null."},
                "previous": {"type": ["string", "null"], "description": "Root-relative URL of the previous page, or null."},
                "next_page": {"type": ["integer", "null"], "format": "int64"},
                "previous_page": {"type": ["integer", "null"], "format": "int64"},
                "results": {"type": "array", "items": item},
            }
        })
    }
}

/// `?limit=25&offset=0`, compatible with clients that address list windows directly.
#[derive(Debug, Clone)]
pub struct LimitOffsetPagination {
    pub default_limit: u64,
    pub max_limit: u64,
}

impl Default for LimitOffsetPagination {
    fn default() -> Self {
        Self { default_limit: 25, max_limit: 100 }
    }
}

impl LimitOffsetPagination {
    pub fn new(default_limit: u64, max_limit: u64) -> Self {
        assert!(default_limit >= 1 && default_limit <= max_limit, "default limit must be within 1..=max");
        Self { default_limit, max_limit }
    }
}

impl Pagination for LimitOffsetPagination {
    fn parse(&self, params: &mut Params) -> Result<PageRequest, RestError> {
        let limit = params.take_u64("limit")?.unwrap_or(self.default_limit);
        let offset = params.take_u64("offset")?.unwrap_or(0);
        if limit == 0 || limit > self.max_limit {
            return Err(RestError::invalid(format!("limit must be between 1 and {}.", self.max_limit)));
        }
        if offset > i64::MAX as u64 {
            return Err(RestError::invalid("offset is out of range."));
        }
        Ok(PageRequest { page: offset / limit + 1, page_size: limit, offset, cursor: None })
    }

    fn envelope(
        &self,
        req: &PageRequest,
        total: u64,
        page: PageData,
        path: &str,
        query: &[(String, String)],
    ) -> Json {
        let next_offset = req.offset.checked_add(req.page_size).filter(|offset| *offset < total);
        let previous_offset = (req.offset > 0).then(|| req.offset.saturating_sub(req.page_size));
        let link = |offset: u64| {
            let mut serializer = form_urlencoded::Serializer::new(String::new());
            serializer.extend_pairs(
                query
                    .iter()
                    .filter(|(key, _)| key != "offset")
                    .map(|(key, value)| (key.as_str(), value.as_str())),
            );
            serializer.append_pair("offset", &offset.to_string());
            format!("{path}?{}", serializer.finish())
        };
        json!({
            "count": total,
            "limit": req.page_size,
            "offset": req.offset,
            "next": next_offset.map(link),
            "previous": previous_offset.map(link),
            "results": page.results,
        })
    }

    fn openapi_parameters(&self) -> Vec<Json> {
        vec![
            query_param(
                "limit",
                "Maximum number of items to return.",
                json!({"type": "integer", "minimum": 1, "maximum": self.max_limit, "default": self.default_limit}),
            ),
            query_param(
                "offset",
                "Zero-based number of matching items to skip.",
                json!({"type": "integer", "minimum": 0, "default": 0}),
            ),
        ]
    }

    fn envelope_schema(&self, item: Json) -> Json {
        json!({
            "type": "object",
            "required": ["count", "limit", "offset", "next", "previous", "results"],
            "properties": {
                "count": {"type": "integer", "format": "int64", "minimum": 0, "description": "Total items matching the query, after authorization scoping."},
                "limit": {"type": "integer", "format": "int64", "minimum": 1, "maximum": self.max_limit},
                "offset": {"type": "integer", "format": "int64", "minimum": 0},
                "next": {"type": ["string", "null"], "description": "Root-relative URL of the next window, or null."},
                "previous": {"type": ["string", "null"], "description": "Root-relative URL of the previous window, or null."},
                "results": {"type": "array", "items": item},
            }
        })
    }
}

/// Opaque primary-key cursor pagination. Results are ordered by primary key descending; custom
/// `ordering` is rejected because a keyset cursor must match the database ordering it represents.
#[derive(Debug, Clone)]
pub struct CursorPagination {
    pub default_page_size: u64,
    pub max_page_size: u64,
}

impl Default for CursorPagination {
    fn default() -> Self {
        Self { default_page_size: 25, max_page_size: 100 }
    }
}

impl CursorPagination {
    pub fn new(default_page_size: u64, max_page_size: u64) -> Self {
        assert!(
            default_page_size >= 1 && default_page_size <= max_page_size,
            "default page size must be within 1..=max"
        );
        Self { default_page_size, max_page_size }
    }
}

impl Pagination for CursorPagination {
    fn parse(&self, params: &mut Params) -> Result<PageRequest, RestError> {
        if params.contains("ordering") {
            return Err(RestError::invalid("Cursor pagination does not support custom ordering."));
        }
        let page_size = params.take_u64("page_size")?.unwrap_or(self.default_page_size);
        if page_size == 0 || page_size > self.max_page_size || page_size >= i64::MAX as u64 {
            return Err(RestError::invalid(format!(
                "page_size must be between 1 and {}.",
                self.max_page_size
            )));
        }
        let cursor = params.take("cursor").map(|raw| decode_cursor(&raw)).transpose()?;
        Ok(PageRequest {
            page: 1,
            page_size,
            offset: 0,
            cursor: Some(cursor.unwrap_or(CursorRequest { value: None, reverse: false })),
        })
    }

    fn envelope(
        &self,
        req: &PageRequest,
        total: u64,
        page: PageData,
        path: &str,
        query: &[(String, String)],
    ) -> Json {
        let cursor = req.cursor.as_ref().expect("cursor pagination creates cursor requests");
        let next_cursor = if cursor.reverse {
            cursor.value.as_ref().and(page.last.as_deref()).map(|value| encode_cursor(value, false))
        } else if page.has_more {
            page.last.as_deref().map(|value| encode_cursor(value, false))
        } else {
            None
        };
        let previous_cursor = if cursor.reverse {
            page.has_more.then_some(page.first.as_deref()).flatten().map(|value| encode_cursor(value, true))
        } else {
            cursor.value.as_ref().and(page.first.as_deref()).map(|value| encode_cursor(value, true))
        };
        let link = |token: String| {
            let mut serializer = form_urlencoded::Serializer::new(String::new());
            serializer.extend_pairs(
                query
                    .iter()
                    .filter(|(key, _)| key != "cursor")
                    .map(|(key, value)| (key.as_str(), value.as_str())),
            );
            serializer.append_pair("cursor", &token);
            format!("{path}?{}", serializer.finish())
        };
        json!({
            "count": total,
            "page_size": req.page_size,
            "next": next_cursor.map(link),
            "previous": previous_cursor.map(link),
            "results": page.results,
        })
    }

    fn openapi_parameters(&self) -> Vec<Json> {
        vec![
            query_param(
                "cursor",
                "Opaque cursor returned by a previous response.",
                json!({"type": "string", "maxLength": 512}),
            ),
            query_param(
                "page_size",
                "Items per page.",
                json!({"type": "integer", "minimum": 1, "maximum": self.max_page_size, "default": self.default_page_size}),
            ),
        ]
    }

    fn envelope_schema(&self, item: Json) -> Json {
        json!({
            "type": "object",
            "required": ["count", "page_size", "next", "previous", "results"],
            "properties": {
                "count": {"type": "integer", "format": "int64", "minimum": 0},
                "page_size": {"type": "integer", "format": "int64", "minimum": 1, "maximum": self.max_page_size},
                "next": {"type": ["string", "null"]},
                "previous": {"type": ["string", "null"]},
                "results": {"type": "array", "items": item},
            }
        })
    }

    fn supports_ordering(&self) -> bool {
        false
    }
}

fn encode_cursor(value: &str, reverse: bool) -> String {
    let raw = format!("{}:{value}", if reverse { 'r' } else { 'f' });
    raw.bytes().map(|byte| format!("{byte:02x}")).collect()
}

fn decode_cursor(raw: &str) -> Result<CursorRequest, RestError> {
    if raw.is_empty() || raw.len() > 512 || !raw.len().is_multiple_of(2) {
        return Err(RestError::invalid("cursor is invalid."));
    }
    let bytes = (0..raw.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&raw[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| RestError::invalid("cursor is invalid."))?;
    let decoded = String::from_utf8(bytes).map_err(|_| RestError::invalid("cursor is invalid."))?;
    let (direction, value) =
        decoded.split_once(':').ok_or_else(|| RestError::invalid("cursor is invalid."))?;
    if value.is_empty() || !matches!(direction, "f" | "r") {
        return Err(RestError::invalid("cursor is invalid."));
    }
    Ok(CursorRequest { value: Some(value.to_owned()), reverse: direction == "r" })
}

pub(crate) fn query_param(name: &str, description: &str, schema: Json) -> Json {
    json!({"name": name, "in": "query", "required": false, "description": description, "schema": schema})
}

/// Query parameters being consumed; whatever is left afterwards must be a declared filter.
pub struct Params(Vec<(String, String)>);

impl Params {
    pub fn new(pairs: Vec<(String, String)>) -> Result<Self, RestError> {
        for (i, (k, _)) in pairs.iter().enumerate() {
            if pairs[..i].iter().any(|(k2, _)| k2 == k) {
                return Err(RestError::invalid(format!(
                    "Query parameter '{}' was given more than once.",
                    truncate(k)
                )));
            }
        }
        Ok(Self(pairs))
    }

    pub fn take(&mut self, name: &str) -> Option<String> {
        let i = self.0.iter().position(|(k, _)| k == name)?;
        Some(self.0.remove(i).1)
    }

    fn contains(&self, name: &str) -> bool {
        self.0.iter().any(|(key, _)| key == name)
    }

    pub fn take_u64(&mut self, name: &str) -> Result<Option<u64>, RestError> {
        self.take(name)
            .map(|v| {
                v.parse::<u64>()
                    .map_err(|_| RestError::invalid(format!("{name} must be a non-negative integer.")))
            })
            .transpose()
    }

    pub fn rest(self) -> Vec<(String, String)> {
        self.0
    }
}

fn truncate(s: &str) -> String {
    s.chars().take(60).collect()
}

// ----- filtering / ordering / search --------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FilterOp {
    Exact,
    Gt,
    Gte,
    Lt,
    Lte,
    /// Case-insensitive substring (text fields only).
    Contains,
    /// Case-insensitive prefix (text fields only).
    StartsWith,
}

impl FilterOp {
    fn suffix(self) -> &'static str {
        match self {
            FilterOp::Exact => "exact",
            FilterOp::Gt => "gt",
            FilterOp::Gte => "gte",
            FilterOp::Lt => "lt",
            FilterOp::Lte => "lte",
            FilterOp::Contains => "contains",
            FilterOp::StartsWith => "startswith",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        [Self::Exact, Self::Gt, Self::Gte, Self::Lt, Self::Lte, Self::Contains, Self::StartsWith]
            .into_iter()
            .find(|o| o.suffix() == s)
    }

    fn valid_for(self, kind: FieldKind) -> bool {
        match self {
            FilterOp::Exact => true,
            FilterOp::Gt | FilterOp::Gte | FilterOp::Lt | FilterOp::Lte => matches!(
                kind,
                FieldKind::Integer
                    | FieldKind::Date
                    | FieldKind::Time
                    | FieldKind::DateTime
                    | FieldKind::Decimal
            ),
            FilterOp::Contains | FilterOp::StartsWith => matches!(kind, FieldKind::String | FieldKind::Text),
        }
    }
}

#[derive(Debug, Clone)]
struct FilterField {
    name: &'static str,
    kind: FieldKind,
    ops: Vec<FilterOp>,
}

/// What a client may filter, order and search by, for one resource.
#[derive(Debug, Clone)]
pub struct QuerySpec {
    filters: Vec<FilterField>,
    orderable: Vec<&'static str>,
    searchable: Vec<&'static str>,
    default_ordering: Vec<(&'static str, SortDirection)>,
}

impl QuerySpec {
    /// The model metadata's own allowlists: equality on `filterable` fields, ordering by `sortable`
    /// fields, search over `searchable` fields, newest primary key first.
    pub fn from_meta(meta: &'static ModelMeta) -> Self {
        let named = |pred: fn(&caravel_core::FieldMeta) -> bool| -> Vec<&'static str> {
            meta.fields.iter().filter(|f| pred(f)).map(|f| f.name).collect()
        };
        Self {
            filters: meta
                .fields
                .iter()
                .filter(|f| f.filterable)
                .map(|f| FilterField { name: f.name, kind: f.kind, ops: vec![FilterOp::Exact] })
                .collect(),
            orderable: named(|f| f.sortable),
            searchable: named(|f| f.searchable),
            default_ordering: vec![(meta.primary_key().name, SortDirection::Desc)],
        }
    }

    /// Nothing is filterable, orderable or searchable.
    pub fn closed(meta: &'static ModelMeta) -> Self {
        Self {
            filters: vec![],
            orderable: vec![],
            searchable: vec![],
            default_ordering: vec![(meta.primary_key().name, SortDirection::Desc)],
        }
    }

    /// Additionally allow `ops` on `field` (which must be a model field of a compatible type; this is
    /// checked at registration so a typo cannot silently widen or narrow the API).
    pub fn allow(mut self, meta: &'static ModelMeta, field: &'static str, ops: &[FilterOp]) -> Self {
        let f = meta.field(field).unwrap_or_else(|| panic!("QuerySpec::allow: unknown field '{field}'"));
        for op in ops {
            assert!(
                op.valid_for(f.kind),
                "QuerySpec::allow: {op:?} is not valid for {:?} field '{field}'",
                f.kind
            );
        }
        match self.filters.iter_mut().find(|x| x.name == field) {
            Some(existing) => {
                for op in ops {
                    if !existing.ops.contains(op) {
                        existing.ops.push(*op);
                    }
                }
            }
            None => self.filters.push(FilterField { name: f.name, kind: f.kind, ops: ops.to_vec() }),
        }
        self
    }

    pub fn order_by(mut self, fields: &[&'static str]) -> Self {
        self.orderable = fields.to_vec();
        self
    }

    pub fn search_in(mut self, fields: &[&'static str]) -> Self {
        self.searchable = fields.to_vec();
        self
    }

    pub fn default_ordering(mut self, ordering: &[(&'static str, SortDirection)]) -> Self {
        self.default_ordering = ordering.to_vec();
        self
    }

    /// Check every name against the model, once, at registration.
    pub(crate) fn check_against(&self, meta: &'static ModelMeta) -> Result<(), String> {
        for name in
            self.orderable.iter().chain(&self.searchable).chain(self.default_ordering.iter().map(|(n, _)| n))
        {
            if meta.field(name).is_none() {
                return Err(format!("query spec names unknown field '{name}'"));
            }
        }
        for f in &self.searchable {
            if !matches!(meta.field(f).map(|f| f.kind), Some(FieldKind::String | FieldKind::Text)) {
                return Err(format!("search field '{f}' is not a text field"));
            }
        }
        Ok(())
    }

    /// Parse and validate the client's parameters (pagination already removed).
    pub fn parse(&self, mut params: Params) -> Result<ParsedQuery, RestError> {
        let ordering = match params.take("ordering") {
            None => self.default_ordering.clone(),
            Some(raw) => self.parse_ordering(&raw)?,
        };
        let search = match params.take("search") {
            None => None,
            Some(s) if s.trim().is_empty() => None,
            Some(s) => {
                if self.searchable.is_empty() {
                    return Err(RestError::invalid("This resource does not support search."));
                }
                if s.chars().count() > MAX_SEARCH_CHARS {
                    return Err(RestError::invalid(format!(
                        "search is limited to {MAX_SEARCH_CHARS} characters."
                    )));
                }
                Some(s)
            }
        };
        let mut filters = vec![];
        for (key, raw) in params.rest() {
            let (field, op) = match key.split_once("__") {
                Some((f, o)) => (
                    f,
                    FilterOp::parse(o).ok_or_else(|| {
                        RestError::invalid(format!("Unsupported filter operator in '{}'.", truncate(&key)))
                    })?,
                ),
                None => (key.as_str(), FilterOp::Exact),
            };
            let spec = self.filters.iter().find(|f| f.name == field).ok_or_else(|| {
                RestError::invalid(format!("Unknown query parameter '{}'.", truncate(&key)))
            })?;
            if !spec.ops.contains(&op) {
                return Err(RestError::invalid(format!(
                    "Operator '{}' is not allowed on '{}'.",
                    op.suffix(),
                    spec.name
                )));
            }
            filters.push(Predicate { field: spec.name, op, value: parse_value(spec, &raw)? });
        }
        Ok(ParsedQuery { filters, ordering, search })
    }

    fn parse_ordering(&self, raw: &str) -> Result<Vec<(&'static str, SortDirection)>, RestError> {
        let mut out: Vec<(&'static str, SortDirection)> = vec![];
        for part in raw.split(',') {
            let (dir, name) = match part.strip_prefix('-') {
                Some(n) => (SortDirection::Desc, n),
                None => (SortDirection::Asc, part),
            };
            let field = self
                .orderable
                .iter()
                .find(|f| **f == name)
                .ok_or_else(|| RestError::invalid(format!("Cannot order by '{}'.", truncate(name))))?;
            if out.iter().any(|(f, _)| f == field) {
                return Err(RestError::invalid(format!("Ordering names '{field}' twice.")));
            }
            out.push((field, dir));
        }
        if out.len() > MAX_ORDERING_KEYS {
            return Err(RestError::invalid(format!(
                "At most {MAX_ORDERING_KEYS} ordering fields are allowed."
            )));
        }
        Ok(out)
    }

    /// OpenAPI query parameters for the filters, ordering and search.
    pub fn openapi_parameters(&self) -> Vec<Json> {
        let mut out = vec![];
        for f in &self.filters {
            let schema = match f.kind {
                FieldKind::Integer => json!({"type": "integer", "format": "int64"}),
                FieldKind::Boolean => json!({"type": "boolean"}),
                FieldKind::String | FieldKind::Text => {
                    json!({"type": "string", "maxLength": MAX_FILTER_VALUE_CHARS})
                }
                FieldKind::Date => json!({"type": "string", "format": "date"}),
                FieldKind::Time => json!({"type": "string", "format": "time"}),
                FieldKind::DateTime => json!({"type": "string", "format": "date-time"}),
                FieldKind::Decimal => json!({"type": "string", "format": "decimal"}),
                FieldKind::Enum => json!({"type": "string", "maxLength": MAX_FILTER_VALUE_CHARS}),
                FieldKind::Uuid => json!({"type": "string", "format": "uuid"}),
                FieldKind::Json => json!({"type": "string", "description": "A JSON-encoded value."}),
                // `FieldKind` is `#[non_exhaustive]`: document an unknown kind permissively as a
                // string; server-side validation stays the authority.
                _ => json!({"type": "string"}),
            };
            for op in &f.ops {
                let name = if *op == FilterOp::Exact {
                    f.name.to_owned()
                } else {
                    format!("{}__{}", f.name, op.suffix())
                };
                out.push(query_param(
                    &name,
                    &format!("Filter `{}` ({}).", f.name, op.suffix()),
                    schema.clone(),
                ));
            }
        }
        if !self.orderable.is_empty() {
            let allowed = self.orderable.join(", ");
            out.push(query_param(
                "ordering",
                &format!("Comma-separated fields, `-` prefix for descending (max {MAX_ORDERING_KEYS}). Allowed: {allowed}."),
                json!({"type": "string"}),
            ));
        }
        if !self.searchable.is_empty() {
            out.push(query_param(
                "search",
                &format!("Case-insensitive substring search over: {}.", self.searchable.join(", ")),
                json!({"type": "string", "maxLength": MAX_SEARCH_CHARS}),
            ));
        }
        out
    }
}

fn parse_value(spec: &FilterField, raw: &str) -> Result<Value, RestError> {
    if raw.chars().count() > MAX_FILTER_VALUE_CHARS {
        return Err(RestError::invalid(format!("Filter '{}' value is too long.", spec.name)));
    }
    match spec.kind {
        FieldKind::Integer => raw
            .parse::<i64>()
            .map(|n| Value::BigInt(Some(n)))
            .map_err(|_| RestError::invalid(format!("Filter '{}' expects an integer.", spec.name))),
        FieldKind::Boolean => match raw {
            "true" | "1" => Ok(Value::Bool(Some(true))),
            "false" | "0" => Ok(Value::Bool(Some(false))),
            _ => Err(RestError::invalid(format!("Filter '{}' expects true or false.", spec.name))),
        },
        FieldKind::String | FieldKind::Text => Ok(Value::String(Some(raw.to_owned()))),
        FieldKind::Date => raw
            .parse::<Date>()
            .map(|value| Value::ChronoDate(Some(value)))
            .map_err(|_| RestError::invalid(format!("Filter '{}' expects an ISO date.", spec.name))),
        FieldKind::Time => raw
            .parse::<ChronoTime>()
            .map(|value| Value::ChronoTime(Some(value)))
            .map_err(|_| RestError::invalid(format!("Filter '{}' expects an ISO time.", spec.name))),
        FieldKind::DateTime => raw
            .parse::<DateTimeUtc>()
            .map(|value| Value::ChronoDateTimeUtc(Some(value)))
            .map_err(|_| RestError::invalid(format!("Filter '{}' expects an ISO date-time.", spec.name))),
        FieldKind::Decimal => raw
            .parse::<Decimal>()
            .map(|value| Value::Decimal(Some(value)))
            .map_err(|_| RestError::invalid(format!("Filter '{}' expects a decimal.", spec.name))),
        FieldKind::Enum => Ok(Value::String(Some(raw.to_owned()))),
        FieldKind::Uuid => raw
            .parse::<Uuid>()
            .map(|value| Value::Uuid(Some(value)))
            .map_err(|_| RestError::invalid(format!("Filter '{}' expects a UUID.", spec.name))),
        FieldKind::Json => serde_json::from_str(raw)
            .map(|value| Value::Json(Some(Box::new(value))))
            .map_err(|_| RestError::invalid(format!("Filter '{}' expects JSON.", spec.name))),
        // `FieldKind` is `#[non_exhaustive]`: a kind added in a future framework release must fail
        // closed here rather than silently accept any input.
        _ => Err(RestError::invalid(format!("Filter '{}' has an unsupported value type.", spec.name))),
    }
}

#[derive(Debug, Clone)]
struct Predicate {
    field: &'static str,
    op: FilterOp,
    value: Value,
}

/// A validated list query, ready to apply to a `Select`.
#[derive(Debug, Clone)]
pub struct ParsedQuery {
    filters: Vec<Predicate>,
    ordering: Vec<(&'static str, SortDirection)>,
    search: Option<String>,
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

impl ParsedQuery {
    /// Collision-free fingerprint of everything that changes the counted set
    /// (M6-06): the filters (sorted, so client-supplied parameter order cannot
    /// split the cache) and the search term. Ordering and paging never change
    /// the total and stay out of the key.
    pub(crate) fn count_fingerprint(&self) -> String {
        let mut parts: Vec<String> = self
            .filters
            .iter()
            .map(|p| count_key(&[p.field, &format!("{:?}", p.op), &format!("{:?}", p.value)]))
            .collect();
        parts.sort();
        let search = self.search.as_deref().unwrap_or("");
        let mut keyed: Vec<&str> = parts.iter().map(String::as_str).collect();
        keyed.push(search);
        count_key(&keyed)
    }

    /// Apply filters and search (call **after** authorization scoping, **before** counting).
    ///
    /// Fails closed: a `Contains`/`StartsWith` predicate whose value is not a string is rejected
    /// rather than silently dropped. [`FilterOp::valid_for`] gates those ops to `String`/`Text`
    /// kinds and [`Filter::parse_value`] always yields a string for them, so the rejection arm is
    /// unreachable through the request path today; if that gating ever changes, a malformed filter
    /// must surface as an error, not as a quietly broadened result set (M6-02 audit).
    pub fn filter<M: AdminModel>(
        &self,
        spec: &QuerySpec,
        mut select: Select<M::Entity>,
    ) -> Result<Select<M::Entity>, RestError> {
        for p in &self.filters {
            let col = M::column_by_name(p.field).expect("allowlisted names exist (checked at registration)");
            select = match p.op {
                FilterOp::Exact => select.filter(col.eq(p.value.clone())),
                FilterOp::Gt => select.filter(col.gt(p.value.clone())),
                FilterOp::Gte => select.filter(col.gte(p.value.clone())),
                FilterOp::Lt => select.filter(col.lt(p.value.clone())),
                FilterOp::Lte => select.filter(col.lte(p.value.clone())),
                FilterOp::Contains | FilterOp::StartsWith => {
                    let Value::String(Some(s)) = &p.value else {
                        return Err(RestError::invalid(format!(
                            "filter '{}' requires a string value",
                            p.field
                        )));
                    };
                    let esc = escape_like(&s.to_lowercase());
                    let pattern =
                        if p.op == FilterOp::Contains { format!("%{esc}%") } else { format!("{esc}%") };
                    select.filter(Func::lower(Expr::col(col)).like(LikeExpr::new(pattern).escape('\\')))
                }
            };
        }
        if let Some(term) = &self.search {
            let pattern = format!("%{}%", escape_like(&term.to_lowercase()));
            let mut any = Condition::any();
            for name in &spec.searchable {
                let col = M::column_by_name(name).expect("allowlisted names exist (checked at registration)");
                any = any.add(Func::lower(Expr::col(col)).like(LikeExpr::new(pattern.clone()).escape('\\')));
            }
            select = select.filter(any);
        }
        Ok(select)
    }

    /// Apply ordering, always ending with the primary key so pages are deterministic.
    pub fn order<M: AdminModel>(&self, mut select: Select<M::Entity>) -> Select<M::Entity> {
        let pk = M::META.primary_key().name;
        let mut last_dir = Order::Desc;
        for (name, dir) in &self.ordering {
            let col = M::column_by_name(name).expect("allowlisted names exist (checked at registration)");
            last_dir = match dir {
                SortDirection::Asc => Order::Asc,
                SortDirection::Desc => Order::Desc,
            };
            select = select.order_by(col, last_dir.clone());
        }
        if !self.ordering.iter().any(|(n, _)| *n == pk) {
            select = select.order_by(M::pk_column(), last_dir);
        }
        select
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(q: &[(&str, &str)]) -> Params {
        Params::new(q.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()).unwrap()
    }

    fn empty_page() -> PageData {
        PageData { results: vec![], first: None, last: None, has_more: false }
    }

    #[test]
    fn page_number_bounds() {
        let p = PageNumberPagination::default();
        assert_eq!(
            p.parse(&mut params(&[])).unwrap(),
            PageRequest { page: 1, page_size: 25, offset: 0, cursor: None }
        );
        assert_eq!(p.parse(&mut params(&[("page", "3"), ("page_size", "10")])).unwrap().offset, 20);
        for bad in [
            ("page", "0"),
            ("page", "-1"),
            ("page", "x"),
            ("page_size", "0"),
            ("page_size", "101"),
            ("page", "99999999999999999999"),
        ] {
            assert!(p.parse(&mut params(&[bad])).is_err(), "{bad:?}");
        }
        // The multiplication must not overflow.
        let huge = (i64::MAX as u64).to_string();
        assert!(p.parse(&mut params(&[("page", &huge), ("page_size", "100")])).is_err());
    }

    #[test]
    fn duplicate_parameters_are_rejected() {
        assert!(Params::new(vec![("a".into(), "1".into()), ("a".into(), "2".into())]).is_err());
    }

    #[test]
    fn envelope_links() {
        let p = PageNumberPagination::default();
        let req = PageRequest { page: 2, page_size: 10, offset: 10, cursor: None };
        let query = [("page".into(), "2".into()), ("page_size".into(), "10".into())];
        let e = p.envelope(&req, 25, empty_page(), "/api/v1/notes", &query);
        assert_eq!(
            (
                e["count"].as_u64(),
                e["total_pages"].as_u64(),
                e["next_page"].as_u64(),
                e["previous_page"].as_u64()
            ),
            (Some(25), Some(3), Some(3), Some(1))
        );
        assert_eq!(e["next"], "/api/v1/notes?page_size=10&page=3");
        let e = p.envelope(
            &PageRequest { page: 3, page_size: 10, offset: 20, cursor: None },
            25,
            empty_page(),
            "/api/v1/notes",
            &query,
        );
        assert_eq!(e["next"], Json::Null);
        // Past the end: previous never points beyond the last page.
        let e = p.envelope(
            &PageRequest { page: 9, page_size: 10, offset: 80, cursor: None },
            25,
            empty_page(),
            "/api/v1/notes",
            &query,
        );
        assert_eq!(e["previous"], "/api/v1/notes?page_size=10&page=3");
    }

    #[test]
    fn limit_offset_bounds_and_links() {
        let p = LimitOffsetPagination::new(20, 50);
        assert_eq!(
            p.parse(&mut params(&[])).unwrap(),
            PageRequest { page: 1, page_size: 20, offset: 0, cursor: None }
        );
        assert_eq!(
            p.parse(&mut params(&[("limit", "10"), ("offset", "20")])).unwrap(),
            PageRequest { page: 3, page_size: 10, offset: 20, cursor: None }
        );
        for bad in [
            ("limit", "0"),
            ("limit", "51"),
            ("limit", "-1"),
            ("offset", "-1"),
            ("offset", "x"),
            ("offset", "18446744073709551615"),
        ] {
            assert!(p.parse(&mut params(&[bad])).is_err(), "{bad:?}");
        }

        let query = [("limit".into(), "10".into()), ("offset".into(), "20".into())];
        let envelope = p.envelope(
            &PageRequest { page: 3, page_size: 10, offset: 20, cursor: None },
            35,
            empty_page(),
            "/api/v1/notes",
            &query,
        );
        assert_eq!(envelope["next"], "/api/v1/notes?limit=10&offset=30");
        assert_eq!(envelope["previous"], "/api/v1/notes?limit=10&offset=10");
    }

    #[test]
    fn cursor_tokens_round_trip_and_reject_malformed_input() {
        for (value, reverse) in [("42", false), ("550e8400-e29b-41d4-a716-446655440000", true)] {
            let token = encode_cursor(value, reverse);
            assert_eq!(
                decode_cursor(&token).unwrap(),
                CursorRequest { value: Some(value.to_owned()), reverse }
            );
        }
        for bad in ["", "0", "zz", "00", &"aa".repeat(257)] {
            assert!(decode_cursor(bad).is_err());
        }
        let pagination = CursorPagination::new(3, 10);
        assert!(pagination.parse(&mut params(&[("ordering", "id")])).is_err());
        assert!(pagination.parse(&mut params(&[("page_size", "0")])).is_err());
    }
}
