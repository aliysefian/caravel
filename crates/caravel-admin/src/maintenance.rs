//! Housekeeping the admin needs over time. Plain database functions: run them from a scheduler, a
//! cron job, or the background worker (`caravel worker`), whichever the deployment has.

use std::time::Duration;

use sea_orm::entity::prelude::*;
use sea_orm::{Condition, DatabaseConnection, QueryFilter, TransactionTrait};
use serde_json::json;

use crate::audit::{self, Actor};
use crate::auth::{now, session};

/// Delete sessions that can no longer authenticate anyone: past their absolute lifetime, or idle for
/// longer than `idle_timeout` (use the same value as `AdminConfig::session_idle_timeout`). Returns how many
/// were removed. Safe to run at any time: live sessions are never touched.
pub async fn purge_expired_sessions(db: &DatabaseConnection, idle_timeout: Duration) -> Result<u64, DbErr> {
    let t = now();
    let idle = i64::try_from(idle_timeout.as_secs()).unwrap_or(i64::MAX);
    let res = session::Entity::delete_many()
        .filter(
            Condition::any()
                .add(session::Column::ExpiresAt.lte(t))
                .add(session::Column::LastSeenAt.lte(t.saturating_sub(idle))),
        )
        .exec(db)
        .await?;
    Ok(res.rows_affected)
}

/// Delete audit entries older than `older_than_days`, and record that fact in the log itself
/// (`audit_pruned`, actor `system`, with the count) so retention is never silent. Returns how many entries
/// were removed; when nothing was old enough, nothing is written.
///
/// The deletion and the `audit_pruned` entry are **one transaction**: no reader ever sees entries gone
/// without the note, and if the note cannot be written the deletion is rolled back.
pub async fn prune_audit_log(db: &DatabaseConnection, older_than_days: u32) -> Result<u64, DbErr> {
    let cutoff = now().saturating_sub(i64::from(older_than_days) * 86_400);
    let txn = db.begin().await?;
    let res =
        audit::entity::Entity::delete_many().filter(audit::entity::Column::At.lt(cutoff)).exec(&txn).await?;
    if res.rows_affected > 0 {
        audit::try_record(
            &txn,
            Actor { user_id: None, username: "system" },
            "audit_pruned",
            None,
            None,
            Some(json!({ "deleted": res.rows_affected, "older_than_days": older_than_days })),
        )
        .await?;
    }
    txn.commit().await?;
    Ok(res.rows_affected)
}
