use pgb_core::Db;
use pgb_core::time::now_secs;
use serde_json::Value;

use crate::db::{self, DbResult, Model, SqlValue, fetch_model, fetch_models, quote, select_list};
use crate::models::{BroadcastJob, User};

const MULTIPLE_ROWS: &str = "Multiple rows were found when one or none was required";

fn log_err<T>(result: DbResult<T>, message: &str, fallback: T) -> T {
    match result {
        Ok(value) => value,
        Err(err) => {
            tracing::error!("{message}: {err}");
            fallback
        }
    }
}

async fn one_or_none(db: &Db, tail: &str, binds: Vec<SqlValue>, message: &str) -> Option<BroadcastJob> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<BroadcastJob>(db, &mut conn, &format!("{tail} LIMIT 2"), binds).await
    }
    .await;
    match result {
        Ok(mut rows) if rows.len() <= 1 => rows.pop(),
        Ok(_) => {
            tracing::error!("{message}: {MULTIPLE_ROWS}");
            None
        }
        Err(err) => {
            tracing::error!("{message}: {err}");
            None
        }
    }
}

pub async fn create_job(
    db: &Db,
    created_by: i64,
    target_mode: &str,
    payload_json: &Value,
    delay_ms: i64,
    batch_size: i64,
    batch_delay_ms: i64,
) -> DbResult<BroadcastJob> {
    let result: DbResult<BroadcastJob> = async {
        let mut tx = db.pool().begin().await?;
        let id = db::insert::<BroadcastJob>(
            db,
            &mut tx,
            vec![
                ("created_by", created_by.into()),
                ("status", "draft".into()),
                ("target_mode", target_mode.into()),
                ("payload_json", SqlValue::json(payload_json)),
                ("delay_ms", delay_ms.into()),
                ("batch_size", batch_size.into()),
                ("batch_delay_ms", batch_delay_ms.into()),
                ("cursor_user_id", 0i64.into()),
                ("total_targets", 0i64.into()),
                ("sent_ok", 0i64.into()),
                ("sent_fail", 0i64.into()),
                ("blocked", 0i64.into()),
                ("deleted", 0i64.into()),
                ("floodwait_count", 0i64.into()),
                ("created_at", now_secs().into()),
            ],
        )
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
        let job = fetch_model::<BroadcastJob>(db, &mut tx, "WHERE id = ?", vec![id.into()])
            .await?
            .ok_or(sqlx::Error::RowNotFound)?;
        tx.commit().await?;
        Ok(job)
    }
    .await;
    if let Err(err) = &result {
        tracing::error!("Error creating broadcast job: {err}");
    }
    result
}

pub async fn get_job(db: &Db, job_id: i64) -> Option<BroadcastJob> {
    one_or_none(
        db,
        "WHERE id = ?",
        vec![job_id.into()],
        &format!("Error getting broadcast job {job_id}"),
    )
    .await
}

pub async fn update_job(db: &Db, job_id: i64, values: Vec<(&str, SqlValue)>) -> Option<BroadcastJob> {
    let result: DbResult<Option<BroadcastJob>> = async {
        let mut tx = db.pool().begin().await?;
        if fetch_model::<BroadcastJob>(db, &mut tx, "WHERE id = ?", vec![job_id.into()])
            .await?
            .is_none()
        {
            return Ok(None);
        }
        let set: Vec<_> = values
            .into_iter()
            .filter(|(key, _)| BroadcastJob::column_kind(key).is_some())
            .collect();
        db::update::<BroadcastJob>(db, &mut tx, set, "WHERE id = ?", vec![job_id.into()]).await?;
        let job = fetch_model::<BroadcastJob>(db, &mut tx, "WHERE id = ?", vec![job_id.into()]).await?;
        tx.commit().await?;
        Ok(job)
    }
    .await;
    log_err(result, &format!("Error updating broadcast job {job_id}"), None)
}

pub async fn get_active_job(db: &Db) -> Option<BroadcastJob> {
    one_or_none(
        db,
        "WHERE status = ?",
        vec!["running".into()],
        "Error getting active broadcast job",
    )
    .await
}

pub async fn get_paused_job(db: &Db) -> Option<BroadcastJob> {
    one_or_none(
        db,
        "WHERE status = ? ORDER BY id DESC",
        vec!["paused".into()],
        "Error getting paused broadcast job",
    )
    .await
}

pub async fn get_queued_jobs(db: &Db) -> Vec<BroadcastJob> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<BroadcastJob>(
            db,
            &mut conn,
            "WHERE status = ? ORDER BY id ASC",
            vec!["queued".into()],
        )
        .await
    }
    .await;
    log_err(result, "Error getting queued broadcast jobs", Vec::new())
}

pub async fn get_queue_position(db: &Db, job_id: i64) -> i64 {
    get_queued_jobs(db)
        .await
        .iter()
        .position(|job| job.id == job_id)
        .map_or(0, |index| index as i64 + 1)
}

pub async fn get_next_queued_job(db: &Db) -> Option<BroadcastJob> {
    get_queued_jobs(db).await.into_iter().next()
}

pub async fn count_queued_jobs(db: &Db) -> i64 {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        db::fetch_int(
            db,
            &mut conn,
            "SELECT COUNT(*) FROM broadcast_jobs WHERE status = ?",
            vec!["queued".into()],
        )
        .await
    }
    .await;
    log_err(result, "Error counting queued broadcast jobs", None).unwrap_or(0)
}

pub async fn get_incomplete_jobs(db: &Db) -> Vec<BroadcastJob> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<BroadcastJob>(
            db,
            &mut conn,
            "WHERE (status NOT IN (?, ?)) ORDER BY id DESC",
            vec!["done".into(), "canceled".into()],
        )
        .await
    }
    .await;
    log_err(result, "Error getting incomplete broadcast jobs", Vec::new())
}

pub async fn delete_job(db: &Db, job_id: i64) -> bool {
    let result: DbResult<bool> = async {
        let mut tx = db.pool().begin().await?;
        let deleted = db::delete::<BroadcastJob>(db, &mut tx, "WHERE id = ?", vec![job_id.into()]).await?;
        tx.commit().await?;
        Ok(deleted > 0)
    }
    .await;
    log_err(result, &format!("Error deleting broadcast job {job_id}"), false)
}

fn base_filter(user: &str) -> String {
    format!("({user}.status IS NULL OR ({user}.status != ? AND {user}.status != ? AND {user}.status != ?))")
}

fn base_binds() -> Vec<SqlValue> {
    vec!["ban".into(), "BlockedBot".into(), "DeleteAccount".into()]
}

const ACTIVE_SERVICE_SUBQUERY: &str = "(SELECT DISTINCT services.id AS user_id FROM services \
     WHERE services.enable = ? AND services.expiration_time IS NOT NULL AND services.expiration_time > ?) AS anon_1";
const RESELLER_SUBQUERY: &str =
    "(SELECT DISTINCT reseller_accounts.telegram_id AS user_id FROM reseller_accounts) AS anon_1";

pub async fn count_targets(db: &Db, job_id: i64) -> i64 {
    let Some(job) = get_job(db, job_id).await else {
        return 0;
    };
    let user = quote(db.dialect(), User::TABLE);
    let filter = base_filter(&user);
    let (sql, binds): (String, Vec<SqlValue>) = match job.target_mode.as_str() {
        "all" | "active" => (
            format!("SELECT COUNT(*) FROM {user} WHERE {filter}"),
            base_binds(),
        ),
        "users_with_active_service" => {
            let mut binds = vec![SqlValue::from(true), now_secs().into()];
            binds.extend(base_binds());
            (
                format!(
                    "SELECT COUNT(DISTINCT {user}.id) FROM {user} JOIN {ACTIVE_SERVICE_SUBQUERY} \
                     ON {user}.id = anon_1.user_id WHERE {filter}"
                ),
                binds,
            )
        }
        "reseller_users" => (
            format!(
                "SELECT COUNT(DISTINCT {user}.id) FROM {user} JOIN {RESELLER_SUBQUERY} \
                 ON {user}.id = anon_1.user_id WHERE {filter}"
            ),
            base_binds(),
        ),
        "blocked_users" => (
            format!("SELECT COUNT(*) FROM {user} WHERE {user}.status = ?"),
            vec!["BlockedBot".into()],
        ),
        "banned_users" => (
            format!("SELECT COUNT(*) FROM {user} WHERE {user}.status = ?"),
            vec!["ban".into()],
        ),
        _ => return 0,
    };
    let result = async {
        let mut conn = db.pool().acquire().await?;
        db::fetch_int(db, &mut conn, &sql, binds).await
    }
    .await;
    match result {
        Ok(count) => {
            let count = count.unwrap_or(0);
            update_job(db, job_id, vec![("total_targets", count.into())]).await;
            count
        }
        Err(err) => {
            tracing::error!("Error counting targets for job {job_id}: {err}");
            0
        }
    }
}

pub async fn get_target_users_batch(db: &Db, job_id: i64, cursor_user_id: i64, batch_size: i64) -> Vec<User> {
    let Some(job) = get_job(db, job_id).await else {
        return Vec::new();
    };
    let dialect = db.dialect();
    let user = quote(dialect, User::TABLE);
    let columns = select_list::<User>(dialect, Some(&user));
    let filter = format!("{} AND {user}.id > ?", base_filter(&user));
    let mut filter_binds = base_binds();
    filter_binds.push(cursor_user_id.into());
    let (from, mut binds, condition): (String, Vec<SqlValue>, String) = match job.target_mode.as_str() {
        "all" | "active" => (user.clone(), Vec::new(), filter),
        "users_with_active_service" => (
            format!("{user} JOIN {ACTIVE_SERVICE_SUBQUERY} ON {user}.id = anon_1.user_id"),
            vec![SqlValue::from(true), now_secs().into()],
            filter,
        ),
        "reseller_users" => (
            format!("{user} JOIN {RESELLER_SUBQUERY} ON {user}.id = anon_1.user_id"),
            Vec::new(),
            filter,
        ),
        "blocked_users" | "banned_users" => {
            let status = if job.target_mode == "blocked_users" {
                "BlockedBot"
            } else {
                "ban"
            };
            filter_binds = vec![status.into(), cursor_user_id.into()];
            (
                user.clone(),
                Vec::new(),
                format!("{user}.status = ? AND {user}.id > ?"),
            )
        }
        _ => return Vec::new(),
    };
    binds.extend(filter_binds);
    binds.push(batch_size.into());
    let sql = format!("SELECT {columns} FROM {from} WHERE {condition} ORDER BY {user}.id LIMIT ?");
    let result: DbResult<Vec<User>> = async {
        let rows = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
            .fetch_all(db.pool())
            .await?;
        rows.iter().map(User::from_row).collect()
    }
    .await;
    log_err(
        result,
        &format!("Error getting target users batch for job {job_id}"),
        Vec::new(),
    )
}

pub async fn increment_counters(
    db: &Db,
    job_id: i64,
    sent_ok: i64,
    sent_fail: i64,
    blocked: i64,
    deleted: i64,
    floodwait_count: i64,
) -> bool {
    let mut assignments = Vec::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    for (column, delta) in [
        ("sent_ok", sent_ok),
        ("sent_fail", sent_fail),
        ("blocked", blocked),
        ("deleted", deleted),
        ("floodwait_count", floodwait_count),
    ] {
        if delta != 0 {
            assignments.push(format!("{column}=({column} + ?)"));
            binds.push(delta.into());
        }
    }
    if assignments.is_empty() {
        return true;
    }
    binds.push(job_id.into());
    let sql = format!(
        "UPDATE broadcast_jobs SET {} WHERE broadcast_jobs.id = ?",
        assignments.join(", ")
    );
    let result: DbResult<bool> = async {
        let mut tx = db.pool().begin().await?;
        let matched = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if matched > 0 {
            tx.commit().await?;
        }
        Ok(matched > 0)
    }
    .await;
    log_err(
        result,
        &format!("Error incrementing counters for job {job_id}"),
        false,
    )
}

pub async fn update_cursor(db: &Db, job_id: i64, cursor_user_id: i64) -> bool {
    let result: DbResult<bool> = async {
        let mut tx = db.pool().begin().await?;
        let matched = db::update::<BroadcastJob>(
            db,
            &mut tx,
            vec![("cursor_user_id", cursor_user_id.into())],
            "WHERE id = ?",
            vec![job_id.into()],
        )
        .await?;
        if matched > 0 {
            tx.commit().await?;
        }
        Ok(matched > 0)
    }
    .await;
    log_err(result, &format!("Error updating cursor for job {job_id}"), false)
}
