//! `GET`, `PUT` and `DELETE /{slug}/{id}/{field}` for the file and image fields of a ViewSet's model (ADR-0028).
//!
//! A file belongs to its object: reading it needs what retrieving the object needs, writing it what a partial
//! update needs, with the same scope, object permission, `before_update` hook, `If-Match` and audit entry.

use std::sync::Arc;

use axum::Extension;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{delete, get, put};
use caravel_core::FieldMeta;
use caravel_http::media::{
    MULTIPART_OVERHEAD_BYTES, MediaKey, PART_NAME, Storage, Upload, UploadError, Visibility, content_type,
    discard, key_of, serve,
};
use caravel_orm::AdminModel;
use sea_orm::{ActiveModelTrait, Value as SeaValue};
use serde_json::{Map, Value, json};
use utoipa::openapi::HttpMethod;
use utoipa_axum::router::UtoipaMethodRouter;

use crate::RestError;
use crate::context::{Caller, RestServices};
use crate::doc::{OpDoc, etag_header, if_match_param, if_none_match_param, path_param, security};
use crate::permission::Operation;
use crate::router::{BuildError, MAX_BODY_EXTENSION};
use crate::schema::Schemas;
use crate::viewset::{Handle, IfMatch, ModelResource, Operations, endpoint, pk_schema};

/// One file field of a resource.
struct FileField<R: ModelResource> {
    handle: Arc<Handle<R>>,
    storage: Arc<dyn Storage>,
    field: &'static FieldMeta,
}

impl<R: ModelResource> FileField<R> {
    fn key(&self, object: &R::Model) -> Option<MediaKey> {
        key_of(&object.to_record(), self.field.name)
    }

    /// Load the object for a write, as `PATCH` does.
    async fn writable(&self, caller: &Caller, id: &str, headers: &HeaderMap) -> Result<R::Model, RestError> {
        self.handle.authorize(caller, Operation::PartialUpdate)?;
        let object = self.handle.load(caller, Operation::PartialUpdate, id).await?;
        self.handle.precondition(headers, &object)?;
        Ok(object)
    }

    /// Point the object at `key`, then delete the file it had. Always conditional on the object being unchanged:
    /// of two simultaneous uploads one is refused, so every stored file is either referred to or deleted.
    async fn replace(
        &self,
        caller: &Caller,
        services: &RestServices,
        object: &R::Model,
        key: Option<&MediaKey>,
    ) -> Result<Response, RestError> {
        let column = R::Model::column_by_name(self.field.name)
            .ok_or_else(|| RestError::internal("file field without a column"))?;
        let value = SeaValue::String(key.map(|k| k.as_str().to_owned()));
        let saved = self
            .handle
            .save(caller, services, "update", object, true, move |_, active| active.set(column, value))
            .await?;
        // The hook may have decided on something else; keep whatever the object refers to now.
        let old = self.key(object).filter(|old| self.key(&saved).as_ref() != Some(old));
        discard(&*self.storage, old).await;
        self.handle.respond(StatusCode::OK, &saved)
    }
}

async fn read<R: ModelResource>(
    State(f): State<Arc<FileField<R>>>,
    caller: Caller,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, RestError> {
    f.handle.authorize(&caller, Operation::Retrieve)?;
    let object = f.handle.load(&caller, Operation::Retrieve, &id).await?;
    let key = f.key(&object).ok_or(RestError::NotFound)?;
    let served =
        serve(&*f.storage, &key, &headers, Visibility::Private).await.map_err(RestError::internal)?;
    served.ok_or_else(|| {
        tracing::error!(%key, "a media file is missing from the storage");
        RestError::NotFound
    })
}

async fn upload<R: ModelResource>(
    State(f): State<Arc<FileField<R>>>,
    Extension(services): Extension<RestServices>,
    caller: Caller,
    Path(id): Path<String>,
    req: Request,
) -> Result<Response, RestError> {
    let object = f.writable(&caller, &id, req.headers()).await?;
    let received = Upload::read(req, f.field.max_bytes.unwrap_or(0)).await.map_err(refused)?;
    let (key, content) = received.check(f.handle.meta, f.field).map_err(refused)?;
    f.storage.put(&key, content).await.map_err(RestError::internal)?;
    let result = f.replace(&caller, &services, &object, Some(&key)).await;
    if result.is_err() {
        discard(&*f.storage, Some(key)).await;
    }
    result
}

async fn clear<R: ModelResource>(
    State(f): State<Arc<FileField<R>>>,
    Extension(services): Extension<RestServices>,
    caller: Caller,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, RestError> {
    let object = f.writable(&caller, &id, &headers).await?;
    if object.to_record().get(f.field.name).is_none_or(Value::is_null) {
        return f.handle.respond(StatusCode::OK, &object);
    }
    f.replace(&caller, &services, &object, None).await
}

fn refused(e: UploadError) -> RestError {
    match e {
        UploadError::NotMultipart => RestError::ExpectedMultipart,
        UploadError::TooLarge => RestError::PayloadTooLarge,
        UploadError::Malformed(m) => RestError::invalid(m),
        UploadError::Rejected(m) => RestError::field(PART_NAME, m),
        other => RestError::invalid(other.to_string()),
    }
}

/// The routes of every file field, with their documentation.
pub(crate) fn endpoints<R: ModelResource>(
    h: &Arc<Handle<R>>,
    ops: Operations,
) -> Result<Vec<UtoipaMethodRouter<()>>, BuildError> {
    let (meta, slug) = (h.meta, h.slug);
    let invalid = |m: String| BuildError::Invalid(format!("resource '{slug}': {m}"));
    let mut out = vec![];
    let Some(first) = meta.fields.iter().find(|f| f.kind.is_file()) else { return Ok(out) };
    let Some(storage) = &h.media else {
        return Err(invalid(format!("'{}' is a file field: call ViewSet::media(storage)", first.name)));
    };
    let policy = |op: Operation| h.resource.permission(op);
    let access = |op: Operation| format!("Access: {}.", policy(op).describe());

    for field in meta.fields.iter().filter(|f| f.kind.is_file()) {
        let state = Arc::new(FileField { handle: h.clone(), storage: storage.clone(), field });
        let name = field.name;
        let label = field.label.to_lowercase();
        let path = format!("/{slug}/{{id}}/{name}");
        let id = path_param("id", pk_schema(meta));
        let max = field.max_bytes.unwrap_or(0);
        let doc =
            |id_suffix: &str, summary: String, description: String, params: Vec<Value>, op: Operation| {
                OpDoc {
                    tag: slug.into(),
                    id: format!("{slug}_{name}_{id_suffix}"),
                    summary,
                    description,
                    params,
                    body: None,
                    ok_status: 200,
                    ok_description: "The updated object.".into(),
                    ok_schema: None,
                    ok_headers: Some(etag_header()),
                    not_modified: false,
                    problems: vec![400, 401, 403, 404, 409, 412, 422, 428],
                    security: security(policy(op), slug, op),
                }
            };

        if ops.contains(Operations::RETRIEVE) {
            let op = OpDoc {
                ok_description: "The file.".into(),
                not_modified: true,
                problems: vec![401, 403, 404],
                ..doc(
                    "download",
                    format!("Download the {label} of a {}", meta.verbose_name),
                    format!("404 if there is none. {}", access(Operation::Retrieve)),
                    vec![id.clone(), if_none_match_param()],
                    Operation::Retrieve,
                )
            };
            let types: Map<_, _> = field
                .accept
                .iter()
                .map(|e| {
                    let essence = content_type(e).split(';').next().unwrap_or_default();
                    (essence.to_owned(), json!({ "schema": { "type": "string", "format": "binary" } }))
                })
                .collect();
            let op = op.build_with(|op| op["responses"]["200"]["content"] = types.into()).map_err(invalid)?;
            let router = get(read::<R>).with_state(state.clone());
            out.push(endpoint(&path, HttpMethod::Get, op, Schemas::new(), router));
        }
        if ops.contains(Operations::PARTIAL_UPDATE) {
            let params = vec![id, if_match_param(h.if_match == IfMatch::Required)];
            let mut schemas = Schemas::new();
            let op = OpDoc {
                ok_schema: Some(schemas.add::<R::Response>()),
                problems: vec![400, 401, 403, 404, 409, 412, 413, 415, 422, 428],
                ..doc(
                    "upload",
                    format!("Upload the {label} of a {}", meta.verbose_name),
                    format!(
                        "Replaces the current file. At most {max} bytes; allowed: {}. {}",
                        field.accept.join(", "),
                        access(Operation::PartialUpdate)
                    ),
                    params.clone(),
                    Operation::PartialUpdate,
                )
            };
            let op = op
                .build_with(|op| {
                    op["requestBody"] = json!({ "required": true, "content": { "multipart/form-data": { "schema": {
                        "type": "object",
                        "required": [PART_NAME],
                        "properties": { PART_NAME: { "type": "string", "format": "binary" } },
                    } } } });
                    op["responses"]["415"]["description"] = json!("Content-Type must be multipart/form-data.");
                    op[MAX_BODY_EXTENSION] = json!(max + MULTIPART_OVERHEAD_BYTES);
                })
                .map_err(invalid)?;
            let router = put(upload::<R>).with_state(state.clone());
            out.push(endpoint(&path, HttpMethod::Put, op, schemas, router));

            let mut schemas = Schemas::new();
            let op = OpDoc {
                ok_schema: Some(schemas.add::<R::Response>()),
                ..doc(
                    "remove",
                    format!("Remove the {label} of a {}", meta.verbose_name),
                    format!("Deletes the file; the object stays. {}", access(Operation::PartialUpdate)),
                    params,
                    Operation::PartialUpdate,
                )
            };
            let op = op.build().map_err(invalid)?;
            let router = delete(clear::<R>).with_state(state);
            out.push(endpoint(&path, HttpMethod::Delete, op, schemas, router));
        }
    }
    Ok(out)
}
