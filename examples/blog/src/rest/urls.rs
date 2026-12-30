use std::sync::Arc;

use caravel_http::media::Storage;
use caravel_rest::{RestRouter, ViewSet};
use sea_orm::DatabaseConnection;
use utoipa_axum::routes;

#[allow(unused_imports)]
use super::views::{__path_summary, NoteResource, PostResource, publish_action, summary};

/// All REST routes of the blog. Mounted (with `/api/v1` and the OpenAPI document) by `crate::rest_api`.
pub fn router(db: DatabaseConnection, media: Arc<dyn Storage>) -> RestRouter<DatabaseConnection> {
    RestRouter::new()
        // ViewSet: list/retrieve/create/update/patch/destroy, the `cover` and `attachment` files, and the
        // `publish` action.
        .viewset(ViewSet::new(PostResource, db.clone()).media(media).action(publish_action()))
        // Notes: owner-only rows (row-level permissions, ADR-0020). Default
        // model-grant permissions + the resource's `scope`.
        .viewset(ViewSet::new(NoteResource, db))
        // Function-based view in a nested router: GET /api/v1/blog/summary.
        .nest("/blog", RestRouter::new().routes(routes!(summary)))
}
