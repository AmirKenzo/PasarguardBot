use pgb_core::time::{cutoff_days_ago, now_secs};
use pgb_services::Ctx;

const AUDIT_LOG_RETENTION_DAYS: i64 = 180;

pub async fn purge_old_audit_logs(ctx: &Ctx) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let sql = db.sql("DELETE FROM audit_logs WHERE created_at < ?");
    let removed = sqlx::query(&sql)
        .bind(cutoff_days_ago(now_secs(), AUDIT_LOG_RETENTION_DAYS))
        .execute(db.pool())
        .await?
        .rows_affected();
    if removed > 0 {
        tracing::info!(
            "[JOB] purge_old_audit_logs | removed={removed} older_than_days={AUDIT_LOG_RETENTION_DAYS}"
        );
    }
    Ok(())
}
