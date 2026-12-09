use caravel_rest::{RestRouter, ViewSet};
use sea_orm::DatabaseConnection;

use super::views::{{Model}}Resource;

/// REST routes of the `{{slug}}` app: `GET/POST /{{slug}}`, `GET/PUT/PATCH/DELETE /{{slug}}/{id}`.
/// Merge it into the project's router (see `rest_router` in `src/lib.rs`).
pub fn router(db: DatabaseConnection) -> RestRouter {
    RestRouter::new().viewset(ViewSet::new({{Model}}Resource, db))
}
