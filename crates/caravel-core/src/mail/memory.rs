use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;

use super::{MailError, MailMessage, Mailer};

/// Keeps every message in memory instead of delivering it, for tests. Clones
/// share the same outbox. It grows until [`MemoryMailer::take`] is called, so
/// do not use it in a long-running process.
#[derive(Debug, Clone, Default)]
pub struct MemoryMailer {
    outbox: Arc<Mutex<Vec<MailMessage>>>,
}

impl MemoryMailer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Copies of the captured messages, oldest first.
    pub fn messages(&self) -> Vec<MailMessage> {
        self.outbox().clone()
    }

    /// The captured messages, oldest first, leaving the outbox empty.
    pub fn take(&self) -> Vec<MailMessage> {
        std::mem::take(&mut *self.outbox())
    }

    fn outbox(&self) -> MutexGuard<'_, Vec<MailMessage>> {
        // A push or a take cannot leave the vector half-updated.
        self.outbox.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl Mailer for MemoryMailer {
    async fn send(&self, message: &MailMessage) -> Result<(), MailError> {
        self.outbox().push(message.clone());
        Ok(())
    }
}
