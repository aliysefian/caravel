use std::time::Duration;

use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use redis::{Client, RedisError};
use tokio::sync::Mutex;

/// The one connection the rate limiter and the cache each keep, opened on first use and tuned so that a
/// request never hangs on a dead Redis: one short attempt, 1 s timeouts, then the caller does without.
pub(crate) struct RedisConnection {
    client: Client,
    slot: Mutex<Option<ConnectionManager>>,
}

impl RedisConnection {
    pub(crate) fn new(client: Client) -> Self {
        Self { client, slot: Mutex::new(None) }
    }

    pub(crate) async fn get(&self) -> Result<ConnectionManager, RedisError> {
        let mut slot = self.slot.lock().await;
        if let Some(conn) = &*slot {
            return Ok(conn.clone());
        }
        let config = ConnectionManagerConfig::new()
            .set_number_of_retries(1)
            .set_connection_timeout(Some(Duration::from_secs(1)))
            .set_response_timeout(Some(Duration::from_secs(1)));
        let conn = ConnectionManager::new_with_config(self.client.clone(), config).await?;
        Ok(slot.insert(conn).clone())
    }

    /// Call with every error of a command. The manager replaces a connection after I/O errors only: if a
    /// *reconnect* was refused for another reason (Redis still loading its data, a changed password), it
    /// would repeat that answer until the process restarts. So start over after any such refusal.
    pub(crate) async fn discard_if_refused(&self, error: &RedisError) {
        if !error.is_io_error() && !is_about_the_command(error) {
            *self.slot.lock().await = None;
        }
    }
}

/// Redis is fine and refused this one command: a foreign key of another type, no memory left, an ACL.
pub(crate) fn is_about_the_command(error: &RedisError) -> bool {
    matches!(error.code(), Some("WRONGTYPE" | "OOM" | "NOPERM"))
}
