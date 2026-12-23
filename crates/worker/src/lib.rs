use pgb_core::telemetry::Shutdown;
use pgb_services::Ctx;

mod jobs;
mod scheduler;

pub async fn run(ctx: Ctx, shutdown: Shutdown) {
    let scheduler = scheduler::Scheduler::new(ctx, jobs::jobs());
    tracing::info!(jobs = ?scheduler.job_ids(), "[SCHEDULER] Started");
    scheduler.run(shutdown).await;
}
