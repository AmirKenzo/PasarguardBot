use std::time::Duration;

use grammers_client::InvocationError;
use grammers_client::client::UpdateStream;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::Bot;

const HANDLER_DRAIN: Duration = Duration::from_secs(20);
const RETRY_AFTER_ERROR: Duration = Duration::from_secs(5);

pub async fn run_updates(bot: Bot, mut stream: UpdateStream, shutdown: CancellationToken) {
    let tracker = TaskTracker::new();
    loop {
        let next = tokio::select! {
            _ = shutdown.cancelled() => break,
            next = stream.next() => next,
        };
        match next {
            Ok(update) => {
                let bot = bot.clone();
                tracker.spawn(async move {
                    let router_bot = bot.clone();
                    if let Err(err) =
                        tokio::spawn(async move { router_bot.router().dispatch(&bot, update).await }).await
                    {
                        tracing::error!("[TELEGRAM] update dispatch failed: {err}");
                    }
                });
            }
            Err(InvocationError::Dropped(reason)) => {
                tracing::warn!("[TELEGRAM] update stream closed: {reason}");
                break;
            }
            Err(err) => {
                tracing::warn!("[TELEGRAM] receiving updates failed: {err}");
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    _ = tokio::time::sleep(RETRY_AFTER_ERROR) => {}
                }
            }
        }
    }
    tracker.close();
    if tokio::time::timeout(HANDLER_DRAIN, tracker.wait()).await.is_err() {
        tracing::warn!(
            "[TELEGRAM] {} handler task(s) still running after {}s",
            tracker.len(),
            HANDLER_DRAIN.as_secs()
        );
    }
}
