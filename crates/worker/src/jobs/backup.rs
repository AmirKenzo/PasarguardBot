use std::time::Duration;

use pgb_core::telemetry::Shutdown;
use pgb_services::{Ctx, backups};
use tokio::time::Instant;

use crate::scheduler::{publish_run, run_caught};

const ID: &str = "bot_backup";
const SETTINGS_POLL: Duration = Duration::from_secs(60);

pub async fn run(ctx: Ctx, first_delay: Duration, shutdown: Shutdown) {
    let mut wake_at = Instant::now() + first_delay;
    let mut hours = None;
    let mut due: Option<Instant> = None;
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep_until(wake_at) => {}
        }

        let current = backups::interval_hours(&ctx).await;
        let interval = Duration::from_secs(current.unsigned_abs() * 3600);
        if hours != Some(current) {
            hours = Some(current);
            due = (current > 0).then(|| Instant::now() + interval);
            if due.is_some() {
                tracing::info!("[SCHEDULER] Backup job rescheduled | every={current}h");
            } else {
                tracing::info!("[SCHEDULER] Backup job paused (interval=0)");
            }
            publish_run(&ctx, ID, None, due).await;
        }
        if due.is_some_and(|at| at <= Instant::now()) {
            let started = pgb_core::time::now_f64();
            if let Err(err) = run_caught(Box::pin(send_backup(&ctx))).await {
                tracing::error!(job = ID, "job failed: {err:#}");
            }
            due = Some(Instant::now() + interval);
            publish_run(&ctx, ID, Some(started), due).await;
        }

        let poll_at = Instant::now() + SETTINGS_POLL;
        wake_at = due.map_or(poll_at, |at| at.min(poll_at));
    }
}

async fn send_backup(ctx: &Ctx) -> anyhow::Result<()> {
    let result = backups::run_backup_and_send(ctx, "auto").await?;
    if result.ok {
        tracing::info!("[JOB] Backup sent successfully");
    } else {
        tracing::warn!("[JOB] Backup skipped/failed: {}", result.message);
    }
    Ok(())
}
