use std::sync::Arc;

use pgb_core::AppContext;
use pgb_core::send_queue::{EnqueueError, Outgoing, Target};
use pgb_telegram::{QueueWorker, TelegramClient};
use tokio_util::task::TaskTracker;

pub mod backups;
pub mod billing;
pub mod bot_reseller;
pub mod broadcast;
pub mod business;
pub mod channel_gate;
pub mod help;
pub mod lifecycle;
mod log_language;
pub mod migration;
pub mod panels;
pub mod payments;
pub mod pricing;
pub mod pyval;
pub mod reseller;
pub mod subscriptions;
pub mod support;
#[cfg(test)]
mod tests;
pub mod theme;
mod user_contact;
pub mod users;
pub mod webapp;

pub use log_language::LogText;

#[derive(Clone)]
pub struct Ctx {
    pub app: AppContext,
    pub tg: TelegramClient,
    queue: Arc<QueueWorker>,
    log_tasks: TaskTracker,
}

impl Ctx {
    pub fn new(app: AppContext, tg: TelegramClient) -> Self {
        let queue = Arc::new(QueueWorker::from_context(
            tg.clone(),
            &app.config,
            app.db.clone(),
            app.redis.clone(),
        ));
        Self {
            app,
            tg,
            queue,
            log_tasks: TaskTracker::new(),
        }
    }

    pub fn queue_worker(&self) -> Arc<QueueWorker> {
        Arc::clone(&self.queue)
    }

    pub async fn enqueue(&self, target: Target, outgoing: Outgoing) -> bool {
        match self
            .app
            .send_queue
            .enqueue(target.clone(), outgoing.clone())
            .await
        {
            Ok(()) => true,
            Err(EnqueueError::Unavailable) => {
                self.queue.deliver_direct(&target, &outgoing).await;
                true
            }
            Err(err) => {
                tracing::warn!("send_queue lpush failed: {err}");
                false
            }
        }
    }

    pub async fn enqueue_user(&self, user_id: i64, outgoing: Outgoing) -> bool {
        self.enqueue(Target::Entity(user_id), outgoing).await
    }
}
