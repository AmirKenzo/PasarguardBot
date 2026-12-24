use chrono::{Duration as ChronoDuration, Local, TimeZone};
use pgb_core::Db;
use pgb_core::i18n::{fa, fa_with};
use pgb_core::time::now_secs;
use sqlx::AnyConnection;

use crate::db::{self, DbResult, SqlValue, fetch_model, fetch_models};
use crate::models::DiscountCode;
use crate::repo::cryptopayments::shared::{column_values, is_integrity_error};

pub const MAX_USES: i64 = i32::MAX as i64;

fn local_days_from_now(days: i64) -> i64 {
    let target = Local::now().naive_local() + ChronoDuration::days(days);
    match Local.from_local_datetime(&target).earliest() {
        Some(dt) => dt.timestamp(),
        None => now_secs() + days * 86_400,
    }
}

fn round1(value: f64) -> f64 {
    format!("{value:.1}").parse().unwrap_or(value)
}

async fn by_code(db: &Db, code: &str) -> DbResult<Option<DiscountCode>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<DiscountCode>(db, &mut conn, "WHERE code = ?", vec![code.into()]).await
}

#[allow(clippy::too_many_arguments)]
pub async fn create_discount_code(
    db: &Db,
    code: &str,
    discount_percentage: i64,
    is_public: Option<&str>,
    user_id: Option<i64>,
    expiration_days: i64,
    expiration_seconds: Option<i64>,
    usage_limit: Option<i64>,
    per_user_limit: Option<i64>,
) -> DbResult<Option<bool>> {
    let code = code.trim().to_uppercase();
    tracing::debug!("Creating discount code: {code} with percentage: {discount_percentage}");
    if by_code(db, &code).await?.is_some() {
        tracing::warn!("Discount code {code} already exists; cannot create duplicate.");
        return Ok(None);
    }
    let is_public = match is_public {
        None | Some("") => false,
        Some(text) => !text.eq_ignore_ascii_case("false"),
    };
    let expiration_date = match expiration_seconds {
        Some(seconds) => now_secs() + seconds,
        None => local_days_from_now(expiration_days),
    };
    let result = async {
        let mut tx = db.pool().begin().await?;
        db::insert::<DiscountCode>(
            db,
            &mut tx,
            vec![
                ("code", code.as_str().into()),
                ("discount_percentage", discount_percentage.into()),
                ("is_public", is_public.into()),
                ("user_id", user_id.into()),
                ("expiration_date", expiration_date.into()),
                ("usage_limit", usage_limit.unwrap_or(1).into()),
                ("per_user_limit", per_user_limit.into()),
                ("times_used", 0i64.into()),
                ("created_at", now_secs().into()),
            ],
        )
        .await?;
        tx.commit().await
    };
    match result.await {
        Ok(()) => {
            tracing::info!("Discount code {code} created successfully.");
            Ok(Some(true))
        }
        Err(err) if is_integrity_error(&err) => {
            tracing::error!("Integrity error while creating discount code: {err}");
            Ok(None)
        }
        Err(err) => {
            tracing::error!("Failed to create discount code: {err}");
            Ok(None)
        }
    }
}

pub async fn extend_discount(db: &Db, code: &str, seconds: i64) -> bool {
    if seconds <= 0 {
        return false;
    }
    let result = async {
        let mut tx = db.pool().begin().await?;
        let Some(row) = fetch_model::<DiscountCode>(db, &mut tx, "WHERE code = ?", vec![code.into()]).await?
        else {
            tracing::debug!("Discount code not found code={code}");
            return Ok(false);
        };
        let Some(expiration) = row.expiration_date else {
            return Err(anyhow::anyhow!(
                "unsupported operand type(s) for +=: 'NoneType' and 'int'"
            ));
        };
        db::update::<DiscountCode>(
            db,
            &mut tx,
            vec![("expiration_date", (expiration + seconds).into())],
            "WHERE id = ?",
            vec![row.id.into()],
        )
        .await?;
        tx.commit().await?;
        tracing::debug!("Discount code extended code={code} seconds={seconds}");
        anyhow::Ok(true)
    };
    match result.await {
        Ok(extended) => extended,
        Err(err) => {
            tracing::error!("Discount code extension failed: {err}");
            false
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscountClaim {
    pub claimed: bool,
    pub exhausted: bool,
}

async fn uses_by_user(
    db: &Db,
    conn: &mut AnyConnection,
    code_id: i64,
    user_id: i64,
) -> DbResult<Option<i64>> {
    sqlx::query_scalar(&db.sql("SELECT times_used FROM discount_code_uses WHERE code_id = ? AND user_id = ?"))
        .bind(code_id)
        .bind(user_id)
        .fetch_optional(conn)
        .await
}

// The caller holds the lock on the code's row, so two claims of one user cannot both read the old count.
// Uses are counted for codes without a per-user limit too, so a limit set later knows about them.
async fn count_user_use(
    db: &Db,
    conn: &mut AnyConnection,
    code_id: i64,
    user_id: i64,
    per_user_limit: Option<i64>,
) -> DbResult<bool> {
    let used = uses_by_user(db, conn, code_id, user_id).await?;
    if per_user_limit.is_some_and(|limit| used.unwrap_or(0) >= limit) {
        return Ok(false);
    }
    let sql = if used.is_some() {
        "UPDATE discount_code_uses SET times_used = times_used + 1 WHERE code_id = ? AND user_id = ?"
    } else {
        "INSERT INTO discount_code_uses (code_id, user_id, times_used) VALUES (?, ?, 1)"
    };
    sqlx::query(&db.sql(sql))
        .bind(code_id)
        .bind(user_id)
        .execute(conn)
        .await?;
    Ok(true)
}

pub async fn forget_user_uses(db: &Db, conn: &mut AnyConnection, code_id: i64) -> DbResult<()> {
    sqlx::query(&db.sql("DELETE FROM discount_code_uses WHERE code_id = ?"))
        .bind(code_id)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn claim_discount_use(db: &Db, code: &str, user_id: Option<i64>) -> DiscountClaim {
    let now = now_secs();
    let result = async {
        let mut tx = db.pool().begin().await?;
        let owner = match user_id {
            Some(_) => "user_id = ?",
            None => "user_id IS NULL",
        };
        let sql = format!(
            "UPDATE discount_codes SET times_used = (COALESCE(times_used, 0) + 1) \
             WHERE code = ? AND (usage_limit IS NULL OR COALESCE(times_used, 0) < usage_limit) \
             AND (expiration_date IS NULL OR expiration_date >= ?) AND (is_public = ? OR {owner})"
        );
        let mut binds: Vec<SqlValue> = vec![code.into(), now.into(), true.into()];
        if let Some(user_id) = user_id {
            binds.push(user_id.into());
        }
        let matched = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if matched != 1 {
            tx.rollback().await?;
            return DbResult::Ok(None);
        }
        let row = fetch_model::<DiscountCode>(db, &mut tx, "WHERE code = ?", vec![code.into()]).await?;
        if let (Some(row), Some(user_id)) = (&row, user_id)
            && !count_user_use(db, &mut tx, row.id, user_id, row.per_user_limit).await?
        {
            tx.rollback().await?;
            return Ok(None);
        }
        let usage = row.map(|row| (row.times_used, row.usage_limit));
        tx.commit().await?;
        Ok(Some(usage))
    };
    match result.await {
        Ok(None) => DiscountClaim {
            claimed: false,
            exhausted: false,
        },
        Ok(Some(usage)) => DiscountClaim {
            claimed: true,
            exhausted: matches!(usage, Some((used, Some(limit))) if used.unwrap_or(0) >= limit),
        },
        Err(err) => {
            tracing::error!("Discount claim failed code={code}: {err}");
            DiscountClaim {
                claimed: false,
                exhausted: false,
            }
        }
    }
}

pub async fn release_discount_use(db: &Db, code: &str, user_id: i64) {
    let result = async {
        let mut tx = db.pool().begin().await?;
        sqlx::query(&db.sql(
            "UPDATE discount_codes SET times_used = (COALESCE(times_used, 0) - 1) \
             WHERE code = ? AND COALESCE(times_used, 0) > 0",
        ))
        .bind(code)
        .execute(&mut *tx)
        .await?;
        sqlx::query(&db.sql(
            "UPDATE discount_code_uses SET times_used = times_used - 1 WHERE user_id = ? AND times_used > 0 \
             AND code_id = (SELECT id FROM discount_codes WHERE code = ?)",
        ))
        .bind(user_id)
        .bind(code)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    };
    if let Err(err) = result.await {
        tracing::error!("Discount release failed code={code}: {err}");
    }
}

pub async fn get_code_whith_user_id(db: &Db, user_id: i64) -> Option<DiscountCode> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<DiscountCode>(db, &mut conn, "WHERE user_id = ?", vec![user_id.into()]).await
    };
    match result.await {
        Ok(row) => row,
        Err(err) => {
            tracing::warn!("Discount code lookup failed: {err}");
            None
        }
    }
}

async fn user_uses(db: &Db, code_id: i64, user_id: i64) -> DbResult<i64> {
    let mut conn = db.pool().acquire().await?;
    Ok(uses_by_user(db, &mut conn, code_id, user_id).await?.unwrap_or(0))
}

pub async fn validate_discount_code(
    db: &Db,
    code: &str,
    user_id: Option<i64>,
) -> Result<DiscountCode, &'static str> {
    let row = match by_code(db, code).await {
        Ok(row) => row,
        Err(err) => {
            tracing::warn!("Discount code lookup failed: {err}");
            return Err(fa("errors.discount_check_failed"));
        }
    };
    let Some(row) = row else {
        return Err(fa("errors.discount_not_found"));
    };
    if let Some(expiration) = row.expiration_date.filter(|v| *v != 0)
        && expiration < now_secs()
    {
        return Err(fa("errors.discount_expired"));
    }
    let (Some(used), Some(limit)) = (row.times_used, row.usage_limit) else {
        tracing::warn!("Discount code lookup failed: '>=' not supported between instances");
        return Err(fa("errors.discount_check_failed"));
    };
    if used >= limit {
        return Err(fa("errors.discount_exhausted"));
    }
    if !row.is_public.unwrap_or(false) && row.user_id != user_id {
        return Err(fa("errors.discount_not_for_user"));
    }
    if let (Some(limit), Some(user_id)) = (row.per_user_limit, user_id) {
        match user_uses(db, row.id, user_id).await {
            Ok(used) if used >= limit => return Err(fa("errors.discount_used_by_user")),
            Ok(_) => {}
            Err(err) => {
                tracing::warn!("Discount use lookup failed: {err}");
                return Err(fa("errors.discount_check_failed"));
            }
        }
    }
    Ok(row)
}

pub async fn discount_get_by_code(db: &Db, code: &str) -> Option<DiscountCode> {
    match by_code(db, code).await {
        Ok(row) => row,
        Err(err) => {
            tracing::warn!("Discount code lookup failed: {err}");
            None
        }
    }
}

pub async fn delete_discount_code(db: &Db, code: &str) -> Result<DiscountCode, String> {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let Some(row) = fetch_model::<DiscountCode>(db, &mut tx, "WHERE code = ?", vec![code.into()]).await?
        else {
            return DbResult::Ok(None);
        };
        db::delete::<DiscountCode>(db, &mut tx, "WHERE id = ?", vec![row.id.into()]).await?;
        forget_user_uses(db, &mut tx, row.id).await?;
        tx.commit().await?;
        Ok(Some(row))
    };
    match result.await {
        Ok(Some(row)) => Ok(row),
        Ok(None) => Err(fa("api_discounts.code_not_found").to_string()),
        Err(err) => {
            tracing::error!("Discount code delete failed: {err}");
            Err(fa_with("api_discounts.delete_failed", &[("error", &err)]))
        }
    }
}

pub async fn get_all_discount_codes(db: &Db) -> Vec<DiscountCode> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<DiscountCode>(db, &mut conn, "ORDER BY created_at DESC", vec![]).await
    };
    match result.await {
        Ok(rows) => rows,
        Err(err) => {
            tracing::error!("Failed to fetch discount code list: {err}");
            Vec::new()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct DiscountStatistics {
    pub total: i64,
    pub active: i64,
    pub inactive: i64,
    pub expired: i64,
    pub exhausted: i64,
    pub expiring_soon: i64,
    pub public: i64,
    pub private: i64,
    pub never_used: i64,
    pub with_usage: i64,
    pub total_uses: i64,
    pub total_capacity: i64,
    pub remaining_uses: i64,
    pub avg_percent: f64,
    pub usage_rate: f64,
    pub most_used: Option<DiscountCode>,
    pub top_used: Vec<DiscountCode>,
    pub highest_percent: Option<DiscountCode>,
    pub newest_code: Option<DiscountCode>,
    pub oldest_code: Option<DiscountCode>,
}

pub async fn get_discount_statistics(db: &Db) -> DiscountStatistics {
    let codes = get_all_discount_codes(db).await;
    let now = now_secs();
    let soon_threshold = local_days_from_now(7);
    let mut stats = DiscountStatistics {
        total: codes.len() as i64,
        ..DiscountStatistics::default()
    };
    if codes.is_empty() {
        return stats;
    }
    let mut percent_sum = 0i64;
    let mut top_candidates = Vec::new();
    for code in &codes {
        let times_used = code.times_used.unwrap_or(0);
        let usage_limit = code.usage_limit.unwrap_or(0);
        let expiration = code.expiration_date.filter(|v| *v != 0);
        let is_expired = expiration.is_some_and(|v| v < now);
        let is_exhausted = usage_limit > 0 && times_used >= usage_limit;
        if !is_expired && !is_exhausted {
            stats.active += 1;
        } else {
            stats.inactive += 1;
        }
        if is_expired {
            stats.expired += 1;
        }
        if is_exhausted {
            stats.exhausted += 1;
        }
        if expiration.is_some_and(|v| !is_expired && v <= soon_threshold) {
            stats.expiring_soon += 1;
        }
        if code.is_public.unwrap_or(false) {
            stats.public += 1;
        } else {
            stats.private += 1;
        }
        if times_used == 0 {
            stats.never_used += 1;
        } else {
            stats.with_usage += 1;
            top_candidates.push(code.clone());
        }
        stats.total_uses += times_used;
        stats.total_capacity += usage_limit;
        stats.remaining_uses += (usage_limit - times_used).max(0);
        percent_sum += code.discount_percentage;
    }
    stats.avg_percent = round1(percent_sum as f64 / codes.len() as f64);
    if stats.total_capacity > 0 {
        stats.usage_rate = round1((stats.total_uses as f64 / stats.total_capacity as f64) * 100.0);
    }
    if !top_candidates.is_empty() {
        let key = |c: &DiscountCode| (c.times_used.unwrap_or(0), c.discount_percentage);
        top_candidates.sort_by_key(|a| std::cmp::Reverse(key(a)));
        stats.most_used = top_candidates.first().cloned();
        stats.top_used = top_candidates.into_iter().take(5).collect();
    }
    let mut highest = &codes[0];
    for code in &codes[1..] {
        if code.discount_percentage > highest.discount_percentage {
            highest = code;
        }
    }
    stats.highest_percent = Some(highest.clone());
    stats.newest_code = codes.first().cloned();
    stats.oldest_code = codes.last().cloned();
    stats
}

pub async fn reset_times_used(db: &Db, code: &str) -> bool {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let Some(row) = fetch_model::<DiscountCode>(db, &mut tx, "WHERE code = ?", vec![code.into()]).await?
        else {
            return DbResult::Ok(false);
        };
        db::update::<DiscountCode>(
            db,
            &mut tx,
            vec![("times_used", 0i64.into())],
            "WHERE id = ?",
            vec![row.id.into()],
        )
        .await?;
        forget_user_uses(db, &mut tx, row.id).await?;
        tx.commit().await?;
        Ok(true)
    };
    match result.await {
        Ok(done) => done,
        Err(err) => {
            tracing::error!("Discount usage reset failed: {err}");
            false
        }
    }
}

pub async fn rename_discount_code(db: &Db, old_code: &str, new_code: &str) -> Result<String, &'static str> {
    let new_code = new_code.trim().to_uppercase();
    if new_code.is_empty() {
        return Err("Invalid new code.");
    }
    let result = async {
        let mut tx = db.pool().begin().await?;
        let Some(row) =
            fetch_model::<DiscountCode>(db, &mut tx, "WHERE code = ?", vec![old_code.into()]).await?
        else {
            return DbResult::Ok(Err("Discount code not found."));
        };
        let taken =
            fetch_model::<DiscountCode>(db, &mut tx, "WHERE code = ?", vec![new_code.as_str().into()])
                .await?;
        if taken.is_some() && new_code != old_code {
            return Ok(Err("This code is already taken."));
        }
        db::update::<DiscountCode>(
            db,
            &mut tx,
            vec![("code", new_code.as_str().into())],
            "WHERE id = ?",
            vec![row.id.into()],
        )
        .await?;
        tx.commit().await?;
        Ok(Ok(new_code.clone()))
    };
    match result.await {
        Ok(outcome) => outcome,
        Err(err) if is_integrity_error(&err) => Err("This code is already taken."),
        Err(err) => {
            tracing::error!("Discount code rename failed: {err}");
            Err("Failed to rename discount code.")
        }
    }
}

pub async fn update_discount_fields(db: &Db, code: &str, fields: Vec<(&str, SqlValue)>) -> bool {
    if fields.is_empty() {
        return false;
    }
    let result = async {
        let mut tx = db.pool().begin().await?;
        let Some(row) = fetch_model::<DiscountCode>(db, &mut tx, "WHERE code = ?", vec![code.into()]).await?
        else {
            return DbResult::Ok(false);
        };
        let set = column_values::<DiscountCode>(fields);
        db::update::<DiscountCode>(db, &mut tx, set, "WHERE id = ?", vec![row.id.into()]).await?;
        tx.commit().await?;
        Ok(true)
    };
    match result.await {
        Ok(done) => done,
        Err(err) => {
            tracing::error!("Discount code update failed: {err}");
            false
        }
    }
}
