use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pgb_core::Db;
use pgb_core::i18n::tr;
use pgb_core::time::now_secs;
use pgb_domain::db::SqlValue;
use pgb_domain::models::BroadcastJob;
use pgb_domain::repo::broadcast as jobs;
use serde_json::{Value, json};
use sqlx::pool::PoolConnection;
use tokio::task::JoinHandle;

use super::markup::sanitize_payload_json;
use super::sender::BroadcastSender;
use crate::Ctx;

const SAVE_PROGRESS_EVERY: usize = 10;
const EMPTY_TARGET_RECHECK_SECONDS: u64 = 3;
const EMPTY_TARGET_RECHECK_ATTEMPTS: u32 = 1;
const COUNT_TARGETS_EVERY_N_BATCHES: u64 = 10;
const LOCK_REDIS_SUFFIX: &str = "cache:broadcast:manager:lock";
const LOCK_TTL_SECONDS: i64 = 7200;
const MYSQL_LOCK_NAME: &str = "broadcast_manager_lock";
const FINISHED_STATUSES: [&str; 3] = ["done", "canceled", "failed"];

static MANAGER: LazyLock<BroadcastManager> = LazyLock::new(BroadcastManager::default);

pub fn manager() -> &'static BroadcastManager {
    &MANAGER
}

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn sleep_secs(seconds: f64) {
    if seconds > 0.0 {
        tokio::time::sleep(Duration::from_secs_f64(seconds)).await;
    }
}

fn completed(job: &BroadcastJob) -> i64 {
    job.sent_ok + job.sent_fail + job.blocked + job.deleted
}

async fn save_progress(db: &Db, job_id: i64, counts: [i64; 5], saved: &mut [i64; 5], last_user_id: i64) {
    let [ok, fail, blocked, deleted, floodwait] = std::array::from_fn(|index| counts[index] - saved[index]);
    jobs::increment_counters(db, job_id, ok, fail, blocked, deleted, floodwait).await;
    *saved = counts;
    jobs::update_cursor(db, job_id, last_user_id).await;
}

#[derive(Default)]
pub struct BroadcastManager {
    sender: BroadcastSender,
    worker: Mutex<Option<(i64, JoinHandle<()>)>>,
    redis_lock_held: AtomicBool,
    mysql_lock_held: AtomicBool,
    mysql_lock: tokio::sync::Mutex<Option<PoolConnection<sqlx::Any>>>,
    runtime_status: Mutex<HashMap<i64, String>>,
    count_targets_batches: AtomicU64,
}

impl BroadcastManager {
    pub fn sender(&self) -> &BroadcastSender {
        &self.sender
    }

    pub fn set_job_runtime_status(&self, job_id: i64, status: &str) {
        guard(&self.runtime_status).insert(job_id, status.to_string());
    }

    pub fn get_job_runtime_status(&self, job_id: i64) -> Option<String> {
        guard(&self.runtime_status).get(&job_id).cloned()
    }

    pub fn clear_job_runtime_status(&self, job_id: i64) {
        guard(&self.runtime_status).remove(&job_id);
    }

    fn lock_held(&self) -> bool {
        self.redis_lock_held.load(Ordering::SeqCst) || self.mysql_lock_held.load(Ordering::SeqCst)
    }

    fn worker_running(&self) -> bool {
        self.worker_job().is_some()
    }

    fn worker_job(&self) -> Option<i64> {
        guard(&self.worker)
            .as_ref()
            .filter(|(_, handle)| !handle.is_finished())
            .map(|(job_id, _)| *job_id)
    }

    pub async fn acquire_lock(&self, ctx: &Ctx, lock_wait_seconds: i64, job_id: Option<i64>) -> bool {
        let db = &ctx.app.db;
        if self.lock_held() {
            return true;
        }

        if let Some(mut conn) = ctx.app.redis.get().await {
            let result: redis::RedisResult<Option<String>> = redis::cmd("SET")
                .arg(ctx.app.redis.key(LOCK_REDIS_SUFFIX))
                .arg(job_id.filter(|id| *id != 0).unwrap_or(1).to_string())
                .arg("NX")
                .arg("EX")
                .arg(LOCK_TTL_SECONDS)
                .query_async(&mut conn)
                .await;
            match result {
                Ok(Some(_)) => {
                    self.redis_lock_held.store(true, Ordering::SeqCst);
                    return true;
                }
                Ok(None) => return false,
                Err(err) => {
                    tracing::warn!("Redis broadcast lock failed, falling back to MySQL: {err}");
                }
            }
        }

        let mut slot = self.mysql_lock.lock().await;
        let result: sqlx::Result<(PoolConnection<sqlx::Any>, Option<i64>)> = async {
            let mut conn = db.pool().acquire().await?;
            let sql = format!("SELECT GET_LOCK('{MYSQL_LOCK_NAME}', {lock_wait_seconds})");
            let row = sqlx::query(&sql).fetch_optional(&mut *conn).await?;
            let value = match row {
                Some(row) => pgb_domain::db::get_opt_i64_at(&row, 0)?,
                None => None,
            };
            Ok((conn, value))
        }
        .await;
        match result {
            Ok((conn, value)) => {
                tracing::debug!("MySQL lock acquire result: {value:?} (1=acquired, 0=timeout, NULL=error)");
                if value == Some(1) {
                    *slot = Some(conn);
                    self.mysql_lock_held.store(true, Ordering::SeqCst);
                    true
                } else {
                    false
                }
            }
            Err(err) => {
                tracing::error!("Error acquiring MySQL lock: {err}");
                false
            }
        }
    }

    pub async fn release_lock(&self, ctx: &Ctx) -> bool {
        if self.redis_lock_held.swap(false, Ordering::SeqCst) {
            if let Some(mut conn) = ctx.app.redis.get().await {
                let result: redis::RedisResult<()> = redis::cmd("DEL")
                    .arg(ctx.app.redis.key(LOCK_REDIS_SUFFIX))
                    .query_async(&mut conn)
                    .await;
                if let Err(err) = result {
                    tracing::warn!("Redis broadcast lock release failed: {err}");
                }
            }
            return true;
        }
        let mut slot = self.mysql_lock.lock().await;
        let Some(mut conn) = slot.take() else {
            tracing::debug!("MySQL lock not held by this manager instance");
            return true;
        };
        self.mysql_lock_held.store(false, Ordering::SeqCst);
        let sql = format!("SELECT RELEASE_LOCK('{MYSQL_LOCK_NAME}')");
        match sqlx::query(&sql).fetch_optional(&mut *conn).await {
            Ok(row) => {
                let released = row.and_then(|row| pgb_domain::db::get_opt_i64_at(&row, 0).ok().flatten());
                tracing::debug!(
                    "MySQL lock release result: {released:?} (1=released, 0=not held, NULL=error)"
                );
                released == Some(1)
            }
            Err(err) => {
                tracing::error!("Error releasing MySQL lock: {err}");
                false
            }
        }
    }

    async fn force_delete_redis_lock(&self, ctx: &Ctx) {
        if let Some(mut conn) = ctx.app.redis.get().await {
            let _: redis::RedisResult<()> = redis::cmd("DEL")
                .arg(ctx.app.redis.key(LOCK_REDIS_SUFFIX))
                .query_async(&mut conn)
                .await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_job(
        &self,
        ctx: &Ctx,
        created_by: i64,
        target_mode: &str,
        payload_json: Value,
        delay_ms: i64,
        batch_size: i64,
        batch_delay_ms: i64,
    ) -> Option<i64> {
        let payload = sanitize_payload_json(&payload_json);
        match jobs::create_job(
            &ctx.app.db,
            created_by,
            target_mode,
            &payload,
            delay_ms,
            batch_size,
            batch_delay_ms,
        )
        .await
        {
            Ok(job) => {
                tracing::info!("Created broadcast job {} by user {created_by}", job.id);
                Some(job.id)
            }
            Err(err) => {
                tracing::error!("Error creating broadcast job: {err}");
                None
            }
        }
    }

    pub async fn count_targets(&self, ctx: &Ctx, job_id: i64) -> i64 {
        jobs::count_targets(&ctx.app.db, job_id).await
    }

    pub async fn send_test(&self, ctx: &Ctx, job_id: i64, admin_id: i64) -> (bool, String) {
        let Some(job) = jobs::get_job(&ctx.app.db, job_id).await else {
            return (false, tr("admin_broadcast.job_not_found", &[]));
        };
        self.sender.send_test(ctx, &job, admin_id).await
    }

    pub async fn cleanup_stuck_jobs(&self, ctx: &Ctx) -> bool {
        let db = &ctx.app.db;
        let Some(active) = jobs::get_active_job(db).await else {
            return false;
        };
        let Some(started_at) = active.started_at.filter(|started| *started != 0) else {
            return false;
        };
        let elapsed = now_secs() - started_at;
        if elapsed <= 3600 {
            return false;
        }
        tracing::warn!(
            "Found stuck job {} running for {elapsed}s, marking as failed",
            active.id
        );
        self.release_lock(ctx).await;
        jobs::update_job(
            db,
            active.id,
            vec![
                ("status", "failed".into()),
                ("error_message", format!("Job stuck for {elapsed} seconds").into()),
                ("finished_at", now_secs().into()),
            ],
        )
        .await;
        true
    }

    async fn stop_worker(&self, timeout: Duration) -> bool {
        let handle = guard(&self.worker).take();
        let Some((_, handle)) = handle else {
            return false;
        };
        if handle.is_finished() {
            return false;
        }
        handle.abort();
        let _ = tokio::time::timeout(timeout, handle).await;
        true
    }

    async fn cleanup_previous_worker(&self, ctx: &Ctx) -> bool {
        let mut cleaned = false;
        if self.worker_running() {
            tracing::warn!("Canceling previous worker task");
            self.stop_worker(Duration::from_secs(1)).await;
            cleaned = true;
        }
        if self.lock_held() {
            cleaned = true;
            self.release_lock(ctx).await;
        }
        if cleaned {
            tokio::time::sleep(Duration::from_millis(100)).await;
            tracing::debug!("Previous worker cleaned up");
        }
        cleaned
    }

    fn spawn_worker(&self, ctx: &Ctx, job_id: i64, lock_already_acquired: bool) {
        let ctx = ctx.clone();
        let handle = tokio::spawn(async move {
            manager().worker_loop(&ctx, job_id, lock_already_acquired).await;
        });
        *guard(&self.worker) = Some((job_id, handle));
    }

    async fn fail_job(&self, ctx: &Ctx, job_id: i64, error: &str) {
        jobs::update_job(
            &ctx.app.db,
            job_id,
            vec![
                ("status", "failed".into()),
                ("error_message", error.into()),
                ("finished_at", now_secs().into()),
            ],
        )
        .await;
    }

    async fn begin_running_job(&self, ctx: &Ctx, job_id: i64, skip_cleanup: bool) -> (bool, String) {
        let db = &ctx.app.db;
        let Some(job) = jobs::get_job(db, job_id).await else {
            return (false, "Job not found".into());
        };
        if job.status != "pending_confirm" && job.status != "queued" {
            return (
                false,
                format!("Job status is {}, expected pending_confirm or queued", job.status),
            );
        }

        if !skip_cleanup {
            if self.worker_running() || self.lock_held() {
                self.cleanup_previous_worker(ctx).await;
            } else {
                self.cleanup_stuck_jobs(ctx).await;
            }
        }

        if let Some(active) = jobs::get_active_job(db).await
            && active.id != job_id
        {
            tracing::warn!(
                "Cannot start job {job_id}: another job {} is running (status={})",
                active.id,
                active.status
            );
            if !skip_cleanup {
                self.cleanup_previous_worker(ctx).await;
            }
            self.fail_job(ctx, active.id, "Replaced by new broadcast").await;
        }

        tracing::info!("Attempting to acquire lock for job {job_id} before starting");
        if !self.acquire_lock(ctx, 0, Some(job_id)).await {
            tracing::error!("Could not acquire lock for job {job_id}. Lock may be held by another process.");
            return (
                false,
                "Could not acquire lock. Another broadcast may be running.".into(),
            );
        }
        let updated = jobs::update_job(
            db,
            job_id,
            vec![("status", "running".into()), ("started_at", now_secs().into())],
        )
        .await;
        if updated.is_none() {
            self.release_lock(ctx).await;
            return (false, "Failed to update job status".into());
        }
        self.set_job_runtime_status(job_id, "running");
        self.spawn_worker(ctx, job_id, true);
        tracing::info!("Broadcast job {job_id} started (lock acquired)");
        (true, "Broadcast started successfully".into())
    }

    pub async fn confirm_start(&self, ctx: &Ctx, job_id: i64) -> (bool, String) {
        self.begin_running_job(ctx, job_id, false).await
    }

    pub async fn pause_job(&self, ctx: &Ctx, job_id: i64) -> (bool, String) {
        let db = &ctx.app.db;
        let Some(job) = jobs::get_job(db, job_id).await else {
            return (false, "Job not found".into());
        };
        if job.status != "running" {
            return (false, format!("Job status is {}, cannot pause", job.status));
        }
        if jobs::update_job(db, job_id, vec![("status", "paused".into())])
            .await
            .is_some()
        {
            self.set_job_runtime_status(job_id, "paused");
            tracing::info!("Broadcast job {job_id} paused");
            return (true, "Job paused successfully".into());
        }
        (false, "Failed to pause job".into())
    }

    pub async fn resume_job(&self, ctx: &Ctx, job_id: i64) -> (bool, String) {
        let db = &ctx.app.db;
        let Some(job) = jobs::get_job(db, job_id).await else {
            return (false, "Job not found".into());
        };
        if job.status != "paused" {
            return (false, format!("Job status is {}, cannot resume", job.status));
        }
        self.cleanup_stuck_jobs(ctx).await;
        self.cleanup_previous_worker(ctx).await;
        tokio::time::sleep(Duration::from_millis(500)).await;

        if let Some(active) = jobs::get_active_job(db).await
            && active.id != job_id
        {
            tracing::warn!("Cannot resume job {job_id}: another job {} is running", active.id);
            self.cleanup_previous_worker(ctx).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            self.fail_job(ctx, active.id, "Replaced by resumed broadcast")
                .await;
        }

        tracing::info!("Attempting to acquire lock for job {job_id} before resuming");
        if !self.acquire_lock(ctx, 3, Some(job_id)).await {
            tracing::error!("Could not acquire lock for job {job_id}. Lock may be held by another process.");
            return (
                false,
                "Could not acquire lock. Another broadcast may be running.".into(),
            );
        }
        if jobs::update_job(db, job_id, vec![("status", "running".into())])
            .await
            .is_none()
        {
            self.release_lock(ctx).await;
            return (false, "Failed to update job status".into());
        }
        self.set_job_runtime_status(job_id, "running");
        self.spawn_worker(ctx, job_id, true);
        tracing::info!("Broadcast job {job_id} resumed (lock acquired)");
        (true, "Job resumed successfully".into())
    }

    pub async fn cancel_job(&self, ctx: &Ctx, job_id: i64) -> (bool, String) {
        let db = &ctx.app.db;
        let Some(job) = jobs::get_job(db, job_id).await else {
            return (false, "Job not found".into());
        };
        if FINISHED_STATUSES.contains(&job.status.as_str()) {
            return (false, format!("Job status is {}, cannot cancel", job.status));
        }
        let worker_job = self.worker_job();
        if worker_job == Some(job_id) {
            tracing::info!("Canceling worker task for job {job_id}");
            self.stop_worker(Duration::from_secs(2)).await;
            // An aborted worker cannot run its own cleanup, so the lock is released here.
            self.release_lock(ctx).await;
        }
        self.set_job_runtime_status(job_id, "canceled");
        let updated = jobs::update_job(
            db,
            job_id,
            vec![("status", "canceled".into()), ("finished_at", now_secs().into())],
        )
        .await;
        let Some(updated) = updated else {
            return (false, "Failed to cancel job".into());
        };
        // Only a started job can own the lock; a draft or queued one must leave the running
        // broadcast alone.
        let started = matches!(job.status.as_str(), "running" | "paused");
        if updated.status == "canceled" && started && worker_job.is_none_or(|id| id == job_id) {
            self.release_lock(ctx).await;
        }
        tracing::info!("Broadcast job {job_id} canceled");
        jobs::delete_job(db, job_id).await;
        self.clear_job_runtime_status(job_id);
        self.sender.clear_job_cache(job_id);
        tracing::info!("Canceled job {job_id} deleted from database");
        (true, "Job canceled successfully".into())
    }

    pub async fn get_status(&self, ctx: &Ctx, job_id: i64) -> Option<Value> {
        let job = jobs::get_job(&ctx.app.db, job_id).await?;
        let total = job.total_targets;
        let done = completed(&job);
        let progress = if total > 0 {
            done as f64 / total as f64 * 100.0
        } else {
            0.0
        };
        let floodwait = job
            .payload_json
            .get("_total_floodwait_seconds")
            .cloned()
            .unwrap_or(json!(0));
        Some(json!({
            "id": job.id,
            "status": job.status,
            "target_mode": job.target_mode,
            "total_targets": total,
            "sent_ok": job.sent_ok,
            "sent_fail": job.sent_fail,
            "blocked": job.blocked,
            "deleted": job.deleted,
            "floodwait_count": job.floodwait_count,
            "total_floodwait_seconds": floodwait,
            "progress_percent": progress,
            "cursor_user_id": job.cursor_user_id,
            "created_at": job.created_at,
            "started_at": job.started_at,
            "finished_at": job.finished_at,
        }))
    }

    pub async fn resume_running_broadcasts(&self, ctx: &Ctx) {
        if let Some(active) = jobs::get_active_job(&ctx.app.db).await {
            tracing::info!("🔄 Resuming broadcast {} after restart", active.id);
            if !self.worker_running() {
                self.spawn_worker(ctx, active.id, false);
                tracing::info!("✅ Worker task restarted for broadcast {}", active.id);
            }
        }
    }

    async fn add_floodwait_seconds(&self, ctx: &Ctx, job_id: i64, seconds: u32) -> Option<BroadcastJob> {
        let job = jobs::get_job(&ctx.app.db, job_id).await?;
        let mut payload = job.payload_json.as_object().cloned().unwrap_or_default();
        let current = payload
            .get("_total_floodwait_seconds")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        payload.insert(
            "_total_floodwait_seconds".into(),
            json!(current + i64::from(seconds)),
        );
        jobs::update_job(
            &ctx.app.db,
            job_id,
            vec![("payload_json", SqlValue::json(&Value::Object(payload)))],
        )
        .await;
        Some(job)
    }

    async fn ensure_worker_lock(&self, ctx: &Ctx, job_id: i64) -> bool {
        let db = &ctx.app.db;
        if let Some(active) = jobs::get_active_job(db).await
            && active.id != job_id
        {
            tracing::warn!(
                "Worker for job {job_id} found another active job {}, cannot start",
                active.id
            );
            self.fail_job(ctx, job_id, &format!("Another job {} is running", active.id))
                .await;
            return false;
        }
        tracing::info!(
            "Worker for job {job_id} attempting to acquire lock (database={:?}, timeout=3s)",
            db.dialect()
        );
        if self.acquire_lock(ctx, 3, Some(job_id)).await {
            return true;
        }
        tracing::error!(
            "Worker for job {job_id} could not acquire lock after 3 seconds. Checking for active jobs..."
        );
        if let Some(active) = jobs::get_active_job(db).await
            && active.id != job_id
        {
            tracing::error!("Active job found: {} (status={})", active.id, active.status);
            self.fail_job(ctx, job_id, &format!("Another job {} is running", active.id))
                .await;
            return false;
        }
        tracing::error!("No active job found, but lock acquisition failed. This may indicate a stuck lock.");
        self.release_lock(ctx).await;
        self.force_delete_redis_lock(ctx).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        if !self.acquire_lock(ctx, 2, Some(job_id)).await {
            tracing::error!("Still cannot acquire lock after force release. Marking job as failed.");
            self.fail_job(ctx, job_id, "Could not acquire lock (stuck lock)")
                .await;
            return false;
        }
        tracing::info!("Lock acquired after force release");
        true
    }

    async fn worker_loop(&self, ctx: &Ctx, job_id: i64, lock_already_acquired: bool) {
        let mut lock_acquired = lock_already_acquired;
        let mut handed_off = false;
        if !lock_already_acquired {
            if !self.ensure_worker_lock(ctx, job_id).await {
                self.finish_worker(ctx, job_id, lock_acquired, handed_off).await;
                return;
            }
            lock_acquired = true;
        }
        tracing::info!("Worker started for job {job_id} (lock acquired={lock_acquired})");
        self.run_jobs(ctx, job_id, &mut lock_acquired, &mut handed_off)
            .await;
        self.finish_worker(ctx, job_id, lock_acquired, handed_off).await;
    }

    async fn finish_worker(&self, ctx: &Ctx, job_id: i64, lock_acquired: bool, handed_off: bool) {
        if lock_acquired {
            tracing::debug!("Releasing lock for job {job_id}");
            if !self.release_lock(ctx).await {
                tracing::warn!("Failed to release lock for job {job_id}");
            }
        } else {
            tracing::debug!("No lock to release for job {job_id} (lock was never acquired)");
        }
        if !handed_off {
            *guard(&self.worker) = None;
        }
        tracing::info!("Worker finished for job {job_id}");
    }

    async fn run_jobs(&self, ctx: &Ctx, job_id: i64, lock_acquired: &mut bool, handed_off: &mut bool) {
        let db = &ctx.app.db;
        let Some(mut job) = jobs::get_job(db, job_id).await else {
            tracing::error!("Job {job_id} not found at worker start");
            self.release_lock(ctx).await;
            return;
        };
        tracing::info!(
            "Job {job_id} initial state: status={}, total_targets={}, cursor={:?}",
            job.status,
            job.total_targets,
            job.cursor_user_id
        );
        self.set_job_runtime_status(job_id, &job.status);
        let mut empty_target_attempts = 0u32;

        loop {
            match self.get_job_runtime_status(job_id).as_deref() {
                Some("canceled") => {
                    tracing::info!("Job {job_id} was canceled, stopping worker");
                    break;
                }
                Some("paused") => {
                    tracing::info!("Job {job_id} is paused, waiting...");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
                _ => {}
            }

            let Some(fresh) = jobs::get_job(db, job_id).await else {
                tracing::error!("Job {job_id} not found in worker");
                break;
            };
            job = fresh;
            match job.status.as_str() {
                "canceled" => {
                    self.set_job_runtime_status(job_id, "canceled");
                    tracing::info!("Job {job_id} was canceled, stopping worker");
                    break;
                }
                "paused" => {
                    self.set_job_runtime_status(job_id, "paused");
                    tracing::info!("Job {job_id} is paused, waiting...");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
                "running" => {}
                other => {
                    tracing::warn!("Job {job_id} status is {other}, stopping worker");
                    break;
                }
            }
            self.set_job_runtime_status(job_id, "running");

            let counter = self.count_targets_batches.fetch_add(1, Ordering::SeqCst) + 1;
            let should_recount = job.total_targets == 0
                || counter == 1
                || counter.is_multiple_of(COUNT_TARGETS_EVERY_N_BATCHES);
            let cursor = job.cursor_user_id.unwrap_or(0);
            if should_recount && (cursor > 0 || job.total_targets == 0) {
                self.count_targets(ctx, job_id).await;
            }

            tracing::info!(
                "Job {job_id}: Fetching users batch (cursor={cursor}, batch_size={})",
                job.batch_size
            );
            let users = jobs::get_target_users_batch(db, job_id, cursor, job.batch_size).await;
            tracing::info!("Job {job_id}: Found {} users in batch", users.len());

            if users.is_empty() {
                let (done, total) = jobs::get_job(db, job_id)
                    .await
                    .map_or((0, 0), |job| (completed(&job), job.total_targets));
                if total > 0 && done >= total {
                    tracing::info!(
                        "Job {job_id}: All {total} targets processed ({done}), finishing immediately"
                    );
                } else {
                    empty_target_attempts += 1;
                    if empty_target_attempts <= EMPTY_TARGET_RECHECK_ATTEMPTS {
                        tracing::info!(
                            "Job {job_id}: No targets after cursor {cursor}; waiting {EMPTY_TARGET_RECHECK_SECONDS}s for newly registered users ({empty_target_attempts}/{EMPTY_TARGET_RECHECK_ATTEMPTS})"
                        );
                        tokio::time::sleep(Duration::from_secs(EMPTY_TARGET_RECHECK_SECONDS)).await;
                        continue;
                    }
                }

                tracing::info!("Job {job_id}: No more users, marking as done");
                if *lock_acquired {
                    self.release_lock(ctx).await;
                    *lock_acquired = false;
                }
                jobs::update_job(
                    db,
                    job_id,
                    vec![("status", "done".into()), ("finished_at", now_secs().into())],
                )
                .await;
                self.clear_job_runtime_status(job_id);
                self.sender.clear_job_cache(job_id);
                tracing::info!(
                    "Job {job_id} completed successfully (status=done, monitor will show final message and delete)"
                );
                *handed_off = self.start_next_queued_broadcast(ctx).await;
                break;
            }
            empty_target_attempts = 0;

            let (mut ok, mut fail, mut blocked, mut deleted, mut floodwait) = (0, 0, 0, 0, 0);
            let mut saved = [0; 5];
            let mut last_user_id = cursor;
            tracing::info!("Job {job_id}: Processing {} users in batch", users.len());

            for (index, user) in users.iter().enumerate() {
                if index > 0 && index.is_multiple_of(SAVE_PROGRESS_EVERY) {
                    let counts = [ok, fail, blocked, deleted, floodwait];
                    save_progress(db, job_id, counts, &mut saved, last_user_id).await;
                }
                if let Some(status @ ("canceled" | "paused")) = self.get_job_runtime_status(job_id).as_deref()
                {
                    tracing::info!("Job {job_id}: Status changed to {status}, stopping batch");
                    break;
                }
                last_user_id = user.id;
                tracing::debug!(
                    "Job {job_id}: Sending to user ID: {} ({}/{})",
                    user.id,
                    index + 1,
                    users.len()
                );

                let mut tally = |status: &str| match status {
                    "ok" => ok += 1,
                    "blocked" => blocked += 1,
                    "deleted" => deleted += 1,
                    _ => fail += 1,
                };

                let seconds = match self.sender.send_to_user(ctx, &job, user.id).await {
                    Ok((_, status)) => {
                        match status {
                            "ok" => {
                                tracing::debug!("Job {job_id}: Successfully sent to user ID: {}", user.id)
                            }
                            "blocked" => {
                                tracing::warn!("🚫 [Job {job_id}] User ID {} blocked the bot", user.id)
                            }
                            "deleted" => tracing::warn!(
                                "🗑️ [Job {job_id}] User ID {} account deleted/deactivated",
                                user.id
                            ),
                            other => tracing::error!(
                                "❌ [Job {job_id}] Failed to send to user ID: {}, status: {other}",
                                user.id
                            ),
                        }
                        tally(status);
                        sleep_secs(job.delay_ms as f64 / 1000.0).await;
                        continue;
                    }
                    Err(seconds) => seconds,
                };

                floodwait += 1;
                tracing::warn!(
                    "⏳ [Job {job_id}] FloodWait for user ID {}: waiting EXACTLY {seconds}s - PAUSING all sends",
                    user.id
                );
                if let Some(fresh) = self.add_floodwait_seconds(ctx, job_id, seconds).await {
                    job = fresh;
                }
                tokio::time::sleep(Duration::from_secs(u64::from(seconds))).await;
                tracing::debug!(
                    "Job {job_id}: FloodWait finished for user ID {}, retrying send...",
                    user.id
                );

                let retry_seconds = match self.sender.send_to_user(ctx, &job, user.id).await {
                    Ok((_, status)) => {
                        tally(status);
                        if status != "ok" && status != "blocked" && status != "deleted" {
                            tracing::error!(
                                "❌ [Job {job_id}] Failed to send to user ID: {} after FloodWait, status: {status}",
                                user.id
                            );
                        }
                        continue;
                    }
                    Err(seconds) => seconds,
                };

                floodwait += 1;
                tracing::warn!(
                    "⏳ [Job {job_id}] User ID {} got FloodWait again: waiting EXACTLY {retry_seconds}s",
                    user.id
                );
                if let Some(fresh) = self.add_floodwait_seconds(ctx, job_id, retry_seconds).await {
                    job = fresh;
                }
                tokio::time::sleep(Duration::from_secs(u64::from(retry_seconds))).await;

                match self.sender.send_to_user(ctx, &job, user.id).await {
                    Ok((_, status)) => {
                        tally(status);
                        if status == "ok" {
                            tracing::info!(
                                "✅ [Job {job_id}] Successfully sent to user ID: {} (after 2nd FloodWait)",
                                user.id
                            );
                        } else if status != "blocked" && status != "deleted" {
                            tracing::error!(
                                "❌ [Job {job_id}] User ID {} failed after 2nd FloodWait, marking as failed",
                                user.id
                            );
                        }
                    }
                    Err(seconds) => {
                        fail += 1;
                        tracing::error!(
                            "❌ [Job {job_id}] Final retry failed for user ID {}: FloodWait: must wait {seconds} seconds",
                            user.id
                        );
                    }
                }
            }

            let counts = [ok, fail, blocked, deleted, floodwait];
            save_progress(db, job_id, counts, &mut saved, last_user_id).await;
            tracing::info!(
                "📊 [Job {job_id}] Batch summary: ✅ {ok} sent | ❌ {fail} failed | 🚫 {blocked} blocked | 🗑️ {deleted} deleted | ⏳ {floodwait} FloodWait | 📍 Cursor: {last_user_id}"
            );

            if job.batch_delay_ms > 0 && users.len() as i64 >= job.batch_size {
                let seconds = job.batch_delay_ms as f64 / 1000.0;
                tracing::info!("⏸️ [Job {job_id}] Waiting {seconds:.1}s before next batch...");
                sleep_secs(seconds).await;
            }
        }
    }

    async fn start_next_queued_broadcast(&self, ctx: &Ctx) -> bool {
        let Some(next) = jobs::get_next_queued_job(&ctx.app.db).await else {
            return false;
        };
        tracing::info!("📢 Starting queued broadcast {}", next.id);
        let (success, message) = Box::pin(self.begin_running_job(ctx, next.id, true)).await;
        if success {
            tracing::info!("✅ Successfully started queued broadcast {}", next.id);
        } else {
            tracing::error!("❌ Failed to start queued broadcast {}: {message}", next.id);
        }
        success
    }
}
