use caravel_rest::{RestRouter, ViewSet};
use sea_orm::DatabaseConnection;
use utoipa_axum::routes;

#[allow(unused_imports)]
use super::views::{__path_summary, PostResource, publish_action, summary};

/// All REST routes of the blog. Mounted (with `/api/v1` and the OpenAPI document) by `crate::rest_api`.
pub fn router(db: DatabaseConnection) -> RestRouter<DatabaseConnection> {
    RestRouter::new()
        // ViewSet: list/retrieve/create/update/patch/destroy + the `publish` action.
        .viewset(ViewSet::new(PostResource, db.clone()).action(publish_action()))
        // Function-based view in a nested router: GET /api/v1/blog/summary.
        .nest("/blog", RestRouter::new().routes(routes!(summary)))
}
