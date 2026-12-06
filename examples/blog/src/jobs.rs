//! A background job, as an application would define one: a serde type plus an `async fn`. The queue, retries and
//! workers are apalis (re-exported by `caravel_tasks`); `Blog::run_workers` (see `lib.rs`) runs it.

use caravel_admin::audit::{self, Actor};
use caravel_tasks::apalis::prelude::*;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::post;

/// "Count the published posts and record the number in the audit log."
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostDigest {
    pub requested_by: String,
}

/// Delivery is at least once, so a handler must be safe to run twice (this one only reads and appends).
pub async fn post_digest(job: PostDigest, db: Data<DatabaseConnection>) -> Result<(), BoxDynError> {
    let published = post::Entity::find().filter(post::Column::Published.eq(true)).count(&*db).await?;
    audit::record(
        &db,
        Actor { user_id: None, username: "worker" },
        "post_digest",
        Some("posts"),
        None,
        Some(json!({ "published": published, "requested_by": job.requested_by })),
    )
    .await;
    Ok(())
}
