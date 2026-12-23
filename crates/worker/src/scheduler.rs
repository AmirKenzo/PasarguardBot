use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use pgb_core::telemetry::Shutdown;
use pgb_services::Ctx;
use rand::Rng;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::jobs::backup;

const STAGGER: Duration = Duration::from_secs(5);
const JITTER: Duration = Duration::from_secs(10);
const RUNS_KEY: &str = "rust_jobs";

type JobFuture<'a> = Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;

pub struct Job {
    pub id: &'static str,
    pub interval: Duration,
    pub run: for<'a> fn(&'a Ctx) -> JobFuture<'a>,
}

pub struct Scheduler {
    ctx: Ctx,
    jobs: Vec<Job>,
}

impl Scheduler {
    pub fn new(ctx: Ctx, jobs: Vec<Job>) -> Self {
        Self { ctx, jobs }
    }

    pub fn job_ids(&self) -> Vec<&'static str> {
        self.jobs.iter().map(|job| job.id).collect()
    }

    pub async fn run(self, shutdown: Shutdown) {
        clear_published_runs(&self.ctx).await;
        let mut set = JoinSet::new();
        let mut first_delay = Duration::ZERO;
        for job in self.jobs {
            set.spawn(job_loop(self.ctx.clone(), job, first_delay, shutdown.clone()));
            first_delay += STAGGER;
        }
        set.spawn(backup::run(self.ctx, first_delay + STAGGER, shutdown));
        while let Some(joined) = set.join_next().await {
            if let Err(err) = joined {
                tracing::error!("[SCHEDULER] a job loop stopped: {err}");
            }
        }
    }
}

async fn job_loop(ctx: Ctx, job: Job, first_delay: Duration, shutdown: Shutdown) {
    let mut next_at = Instant::now() + first_delay;
    publish_run(&ctx, job.id, None, Some(next_at)).await;

    loop {
        let fire_at = next_at + random_jitter();
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep_until(fire_at) => {}
        }

        let started = Instant::now();
        let started_epoch = pgb_core::time::now_f64();
        match run_caught((job.run)(&ctx)).await {
            Ok(()) => tracing::debug!(
                "[JOB] {} completed: {:.2}s",
                job.id,
                started.elapsed().as_secs_f64()
            ),
            Err(err) => tracing::error!(job = job.id, "job failed: {err:#}"),
        }

        let now = Instant::now();
        next_at += job.interval;
        while next_at <= now {
            next_at += job.interval;
        }
        publish_run(&ctx, job.id, Some(started_epoch), Some(next_at)).await;
    }
}

pub async fn run_caught(mut run: JobFuture<'_>) -> anyhow::Result<()> {
    std::future::poll_fn(
        move |cx| match catch_unwind(AssertUnwindSafe(|| run.as_mut().poll(cx))) {
            Ok(poll) => poll,
            Err(panic) => {
                let message = panic
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| panic.downcast_ref::<&str>().copied())
                    .unwrap_or("unknown panic");
                Poll::Ready(Err(anyhow::anyhow!("panicked: {message}")))
            }
        },
    )
    .await
}

fn random_jitter() -> Duration {
    let millis = rand::rng().random_range(0..=JITTER.as_millis() as u64);
    Duration::from_millis(millis)
}

async fn clear_published_runs(ctx: &Ctx) {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return;
    };
    let result: redis::RedisResult<()> = redis::cmd("DEL")
        .arg(ctx.app.redis.key(RUNS_KEY))
        .query_async(&mut conn)
        .await;
    if let Err(err) = result {
        tracing::debug!("cannot clear published job runs: {err}");
    }
}

pub async fn publish_run(ctx: &Ctx, job_id: &str, last_run: Option<f64>, next_run: Option<Instant>) {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return;
    };
    let next_run = next_run
        .map(|at| pgb_core::time::now_f64() + at.saturating_duration_since(Instant::now()).as_secs_f64());
    let value = serde_json::json!({"last_run": last_run, "next_run": next_run}).to_string();
    let result: redis::RedisResult<()> = redis::cmd("HSET")
        .arg(ctx.app.redis.key(RUNS_KEY))
        .arg(job_id)
        .arg(value)
        .query_async(&mut conn)
        .await;
    if let Err(err) = result {
        tracing::debug!(job = job_id, "cannot publish job run: {err}");
    }
}
