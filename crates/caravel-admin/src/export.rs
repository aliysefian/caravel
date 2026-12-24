//! Bounded streaming export of model records: `GET /models/{slug}/export`.
//!
//! The adapter streams the row set ([`caravel_core::ExportStream`], capped at
//! [`MAX_EXPORT_ROWS`]); this module serializes it lazily into a streaming
//! HTTP response — one record per body chunk, pulled as the connection drains —
//! so neither the row set nor the file is ever buffered whole. Truncation is
//! reported with the `X-Caravel-Truncated` response header (`0`/`1`, always
//! present); the decision is made before the first record, since headers
//! precede the body. A database failure *during* the body cannot change the
//! status code (it is already 200): it is logged and the body ends.
//!
//! CSV follows RFC 4180: CRLF record separators, minimal quoting (a field is
//! quoted only when it contains a comma, quote, CR or LF; embedded quotes are
//! doubled), a header row of field names, null as an empty cell. JSON is a
//! plain array of record objects. Both formats ignore `page`/`per_page`: an
//! export is not paginated. Filters, sort and search use the same allowlists
//! as the list endpoint (enforced by `ListQuery::validate` in the adapter).

use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use caravel_core::{DEFAULT_PER_PAGE, MAX_EXPORT_ROWS, ModelMeta, Record, RecordStream};
use caravel_http::ApiError;
use futures_core::Stream;
use serde_json::Value;

use crate::api::{model, parse_list_query, set_header};
use crate::permissions::Action;
use crate::session::Authed;
use crate::site::AdminState;

/// Always present on export responses: `1` when the query matched more records
/// than the export cap allowed, `0` otherwise.
const TRUNCATED: header::HeaderName = header::HeaderName::from_static("x-caravel-truncated");

/// `GET /models/{slug}/export?format=csv|json`
pub(crate) async fn export_records(
    State(state): State<AdminState>,
    auth: Authed,
    Path(slug): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    // `format` is consumed here: parse_list_query rejects unknown parameters.
    let mut format = ExportFormat::Csv;
    let mut query_pairs = Vec::with_capacity(pairs.len());
    for (key, value) in pairs {
        if key == "format" {
            format = ExportFormat::parse(&value)?;
        } else {
            query_pairs.push((key, value));
        }
    }
    let mut query = parse_list_query(query_pairs)?;
    // An export is not paginated: reset the paging so client-supplied values
    // cannot fail validation or silently narrow the row set.
    query.page = 1;
    query.per_page = DEFAULT_PER_PAGE;

    let adapter = model(&state, &auth, &slug, Action::View)?;
    let caller = auth.row_caller();
    let export = adapter.export_stream(&caller, &query, MAX_EXPORT_ROWS).await?;

    let (content_type, extension) = match format {
        ExportFormat::Csv => ("text/csv; charset=utf-8", "csv"),
        ExportFormat::Json => ("application/json; charset=utf-8", "json"),
    };
    let body = match format {
        ExportFormat::Csv => Body::from_stream(CsvStream::new(adapter.meta(), export.records)),
        ExportFormat::Json => Body::from_stream(JsonStream::new(export.records)),
    };
    let mut res = (StatusCode::OK, body).into_response();
    set_header(&mut res, header::CONTENT_TYPE, content_type);
    // The slug matched a registered model, so it is developer-controlled; a
    // malformed header value is dropped by set_header rather than sent raw.
    set_header(
        &mut res,
        header::CONTENT_DISPOSITION,
        &format!("attachment; filename=\"{slug}-export.{extension}\""),
    );
    set_header(&mut res, TRUNCATED, if export.truncated { "1" } else { "0" });
    Ok(res)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Csv,
    Json,
}

impl ExportFormat {
    fn parse(raw: &str) -> Result<Self, ApiError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "csv" => Ok(Self::Csv),
            "json" => Ok(Self::Json),
            _ => Err(ApiError::BadRequest("format must be 'csv' or 'json'".into())),
        }
    }
}

// ----- streaming ----------------------------------------------------------

/// One body chunk per record, pulled by the HTTP layer as the connection
/// drains. Each poll emits at most one chunk and the stream ends with `None`.
/// A record the adapter reports as failed is logged and ends the body: the
/// status code is already 200 by then, so there is nothing left to report.
struct CsvStream {
    /// Field names, in export order: the header row and every record row use
    /// the same order.
    names: Vec<&'static str>,
    /// True until the header row has been emitted.
    header_pending: bool,
    rows: RecordStream,
    /// True once the body has ended (stream exhausted or failed).
    done: bool,
}

impl CsvStream {
    fn new(meta: &ModelMeta, records: RecordStream) -> Self {
        let names = meta.fields.iter().map(|field| field.name).collect();
        Self { names, header_pending: true, rows: records, done: false }
    }
}

impl Stream for CsvStream {
    type Item = Result<Vec<u8>, Infallible>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        if this.header_pending {
            this.header_pending = false;
            let line = this.names.iter().map(|name| csv_quote(name)).collect::<Vec<_>>().join(",");
            return Poll::Ready(Some(Ok(terminate(line))));
        }
        match this.rows.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(record))) => {
                let line = this
                    .names
                    .iter()
                    .map(|name| csv_quote(&csv_cell(&record, name)))
                    .collect::<Vec<_>>()
                    .join(",");
                Poll::Ready(Some(Ok(terminate(line))))
            }
            Poll::Ready(Some(Err(error))) => {
                tracing::error!(error = %error, "export stream failed mid-body");
                this.done = true;
                Poll::Ready(None)
            }
            Poll::Ready(None) => {
                this.done = true;
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

/// RFC 4180 record terminator.
fn terminate(line: String) -> Vec<u8> {
    let mut bytes = line.into_bytes();
    bytes.extend_from_slice(b"\r\n");
    bytes
}

/// Minimal quoting: only commas, quotes, CR and LF force quotes; embedded
/// quotes are doubled.
fn csv_quote(field: &str) -> String {
    if field.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// Render one record value as a CSV cell: null or missing is empty, strings are
/// raw, everything else uses its compact JSON representation.
fn csv_cell(record: &Record, name: &str) -> String {
    match record.get(name) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

/// Chunks: `[`, one per record, `]`.
struct JsonStream {
    /// True until the opening `[` has been emitted.
    open: bool,
    /// True until the first record has been emitted (comma separators).
    first: bool,
    /// True once the closing `]` has been emitted.
    done: bool,
    rows: RecordStream,
}

impl JsonStream {
    fn new(records: RecordStream) -> Self {
        Self { open: true, first: true, done: false, rows: records }
    }
}

impl Stream for JsonStream {
    type Item = Result<Vec<u8>, Infallible>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        if this.open {
            this.open = false;
            return Poll::Ready(Some(Ok(b"[".to_vec())));
        }
        match this.rows.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(record))) => {
                let mut chunk = if this.first { Vec::new() } else { b",".to_vec() };
                this.first = false;
                match serde_json::to_vec(&record) {
                    Ok(bytes) => {
                        chunk.extend_from_slice(&bytes);
                        Poll::Ready(Some(Ok(chunk)))
                    }
                    Err(error) => {
                        // Records come from the database adapter and are
                        // serializable by construction; log rather than abort
                        // mid-write — the status code is already 200.
                        tracing::error!(error = %error, "export record serialization failed");
                        this.done = true;
                        Poll::Ready(Some(Ok(b"]".to_vec())))
                    }
                }
            }
            Poll::Ready(Some(Err(error))) => {
                // The status code is already 200: log and end the body with the
                // closing bracket rather than abort mid-write.
                tracing::error!(error = %error, "export stream failed mid-body");
                this.done = true;
                Poll::Ready(Some(Ok(b"]".to_vec())))
            }
            Poll::Ready(None) => {
                this.done = true;
                Poll::Ready(Some(Ok(b"]".to_vec())))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}
