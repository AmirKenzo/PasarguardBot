use pgb_core::i18n::{fa, fa_with};
use std::collections::BTreeMap;

use pgb_core::Db;
use serde_json::Number;

use crate::db::{self, DbResult, SqlValue, fetch_model, fetch_models, get_opt_i64_at, placeholders};
use crate::models::Plan;
use crate::repo::services::IntArg;

fn py_num(number: &Number) -> String {
    if let Some(int) = number.as_i64() {
        return int.to_string();
    }
    let float = number.as_f64().unwrap_or(0.0);
    if float.is_finite() && float.fract() == 0.0 && float.abs() < 1e16 {
        format!("{float:.1}")
    } else {
        float.to_string()
    }
}

fn num_f64(number: &Number) -> f64 {
    number.as_f64().unwrap_or(0.0)
}

#[allow(clippy::too_many_arguments)]
pub async fn add_plan(
    db: &Db,
    price: &Number,
    storage: &Number,
    duration: i64,
    panel_code: i64,
    plan_type: &str,
    data_limit_reset_strategy: &str,
    ip_limit: i64,
) -> String {
    let result = async {
        let mut tx = db.pool().begin().await?;
        db::insert::<Plan>(
            db,
            &mut tx,
            vec![
                ("price", num_f64(price).into()),
                ("storage", num_f64(storage).into()),
                ("duration", duration.into()),
                ("panel_code", panel_code.into()),
                ("plan_type", plan_type.into()),
                ("data_limit_reset_strategy", data_limit_reset_strategy.into()),
                ("ip_limit", ip_limit.into()),
            ],
        )
        .await?;
        tx.commit().await
    }
    .await;
    if let Err(err) = result {
        return fa_with("admin_plans.add_failed", &[("error", &err)]);
    }
    let plan_type_text = if plan_type == "volume" {
        fa("admin_plans.type_volume")
    } else {
        fa("admin_plans.type_fair_usage")
    };
    let reset_text = match data_limit_reset_strategy {
        "day" => fa("format.reset_day"),
        "week" => fa("format.reset_week"),
        "month" => fa("format.reset_month"),
        "year" => fa("format.reset_year"),
        _ => fa("admin_plans.no_reset"),
    };
    let ip_limit_text = if ip_limit == 0 {
        fa("format.unlimited").to_string()
    } else {
        fa_with("format.ip_limit", &[("count", &ip_limit)])
    };
    let duration_text = if duration == 0 {
        fa("format.unlimited").to_string()
    } else {
        fa_with("format.days", &[("count", &duration)])
    };
    fa_with(
        "admin_plans.added",
        &[
            ("type", &plan_type_text),
            ("price", &py_num(price)),
            ("volume", &py_num(storage)),
            ("duration", &duration_text),
            ("reset", &reset_text),
            ("ip_limit", &ip_limit_text),
        ],
    )
}

pub async fn get_all_plans(db: &Db, panel_code: Option<i64>, duration: Option<i64>) -> Vec<Plan> {
    let mut filters = Vec::new();
    let mut binds = Vec::new();
    if let Some(code) = panel_code.filter(|code| *code != 0) {
        filters.push("plans.panel_code = ?");
        binds.push(SqlValue::from(code));
    }
    if let Some(duration) = duration {
        filters.push("plans.duration = ?");
        binds.push(SqlValue::from(duration));
    }
    let tail = if filters.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", filters.join(" AND "))
    };
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<Plan>(db, &mut conn, &tail, binds).await
    }
    .await;
    result.unwrap_or_else(|err| {
        tracing::error!("Failed to fetch plans: {err}");
        Vec::new()
    })
}

pub async fn get_unique_durations(db: &Db, panel_code: impl IntArg) -> Vec<i64> {
    let Some(code) = panel_code.as_int() else {
        return Vec::new();
    };
    let result = async {
        let rows =
            sqlx::query(&db.sql("SELECT DISTINCT plans.duration FROM plans WHERE plans.panel_code = ?"))
                .bind(code)
                .fetch_all(db.pool())
                .await?;
        rows.iter()
            .map(|row| get_opt_i64_at(row, 0).map(|v| v.unwrap_or(0)))
            .collect::<DbResult<Vec<i64>>>()
    }
    .await;
    match result {
        Ok(mut durations) => {
            durations.sort_unstable();
            durations
        }
        Err(err) => {
            tracing::error!("Failed to fetch durations: {err}");
            Vec::new()
        }
    }
}

pub async fn get_unique_durations_for_panels<C: IntArg>(
    db: &Db,
    panel_codes: &[C],
) -> BTreeMap<i64, Vec<i64>> {
    let mut codes: Vec<i64> = Vec::new();
    for code in panel_codes.iter().filter_map(IntArg::as_int) {
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    let mut out: BTreeMap<i64, Vec<i64>> = codes.iter().map(|code| (*code, Vec::new())).collect();
    if codes.is_empty() {
        return out;
    }
    let sql = format!(
        "SELECT DISTINCT plans.panel_code, plans.duration FROM plans WHERE plans.panel_code IN ({})",
        placeholders(codes.len())
    );
    let binds = codes.iter().map(|code| SqlValue::from(*code)).collect();
    let result = async {
        let rows = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
            .fetch_all(db.pool())
            .await?;
        rows.iter()
            .map(|row| {
                Ok((
                    get_opt_i64_at(row, 0)?.unwrap_or(0),
                    get_opt_i64_at(row, 1)?.unwrap_or(0),
                ))
            })
            .collect::<DbResult<Vec<(i64, i64)>>>()
    }
    .await;
    match result {
        Ok(rows) => {
            for (panel, duration) in rows {
                out.entry(panel).or_default().push(duration);
            }
            for durations in out.values_mut() {
                durations.sort_unstable();
                durations.dedup();
            }
            out
        }
        Err(err) => {
            tracing::error!("Failed to fetch bulk durations: {err}");
            out
        }
    }
}

pub async fn update_plan(
    db: &Db,
    plan_id: impl IntArg,
    new_price: Option<f64>,
    new_storage: Option<f64>,
    new_duration: Option<i64>,
    new_ip_limit: Option<i64>,
) {
    let Some(plan_id) = plan_id.as_int() else {
        return;
    };
    let result = async {
        let mut tx = db.pool().begin().await?;
        if fetch_model::<Plan>(db, &mut tx, "WHERE id = ?", vec![plan_id.into()])
            .await?
            .is_none()
        {
            tracing::debug!("Plan not found plan_id={plan_id}");
            return Ok(());
        }
        let mut set: Vec<(&str, SqlValue)> = Vec::new();
        if let Some(price) = new_price {
            set.push(("price", price.into()));
        }
        if let Some(storage) = new_storage {
            set.push(("storage", storage.into()));
        }
        if let Some(duration) = new_duration {
            set.push(("duration", duration.into()));
        }
        if let Some(ip_limit) = new_ip_limit {
            set.push(("ip_limit", ip_limit.into()));
        }
        db::update::<Plan>(db, &mut tx, set, "WHERE id = ?", vec![plan_id.into()]).await?;
        tx.commit().await?;
        tracing::debug!("Plan updated plan_id={plan_id}");
        Ok::<_, sqlx::Error>(())
    }
    .await;
    if let Err(err) = result {
        tracing::error!("Plan update failed: {err}");
    }
}

#[derive(Debug, Clone, Default)]
pub struct PlanDisplayUpdate {
    pub display_button_text: Option<Option<String>>,
    pub button_style: Option<Option<String>>,
    pub button_icon: Option<Option<i64>>,
    pub clear_button_icon: bool,
}

pub async fn update_plan_display(db: &Db, plan_id: impl IntArg, update: PlanDisplayUpdate) -> bool {
    let Some(plan_id) = plan_id.as_int() else {
        return false;
    };
    let result = async {
        let mut tx = db.pool().begin().await?;
        if fetch_model::<Plan>(db, &mut tx, "WHERE id = ?", vec![plan_id.into()])
            .await?
            .is_none()
        {
            return Ok(false);
        }
        let mut set: Vec<(&str, SqlValue)> = Vec::new();
        if let Some(text) = update.display_button_text {
            set.push(("display_button_text", text.into()));
        }
        if let Some(style) = update.button_style {
            set.push(("button_style", style.into()));
        }
        let icon = if update.clear_button_icon {
            Some(None)
        } else {
            update.button_icon
        };
        if let Some(icon) = icon {
            set.push(("button_icon", icon.into()));
        }
        db::update::<Plan>(db, &mut tx, set, "WHERE id = ?", vec![plan_id.into()]).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(true)
    }
    .await;
    result.unwrap_or_else(|err| {
        tracing::error!("Plan display update failed: {err}");
        false
    })
}

pub async fn reset_plan_display_button(db: &Db, plan_id: impl IntArg) -> bool {
    let Some(plan_id) = plan_id.as_int() else {
        return false;
    };
    let result = async {
        let mut tx = db.pool().begin().await?;
        if fetch_model::<Plan>(db, &mut tx, "WHERE id = ?", vec![plan_id.into()])
            .await?
            .is_none()
        {
            return Ok(false);
        }
        db::update::<Plan>(
            db,
            &mut tx,
            vec![
                ("display_button_text", SqlValue::null_text()),
                ("button_style", SqlValue::null_text()),
                ("button_icon", SqlValue::null_int()),
            ],
            "WHERE id = ?",
            vec![plan_id.into()],
        )
        .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(true)
    }
    .await;
    result.unwrap_or_else(|err| {
        tracing::error!("Plan display reset failed: {err}");
        false
    })
}

#[derive(Debug, Clone, Default)]
pub struct PlanBulkUpdate {
    pub plan_id: Option<i64>,
    pub price: Option<f64>,
    pub storage: Option<f64>,
    pub duration: Option<i64>,
    pub ip_limit: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PlanValues {
    pub price: Option<f64>,
    pub storage: Option<f64>,
    pub duration: Option<i64>,
    pub ip_limit: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ChangedPlan {
    pub plan_id: i64,
    pub old_values: PlanValues,
    pub new_values: PlanValues,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct BulkUpdateResult {
    pub success: bool,
    pub updated_count: i64,
    pub errors: Vec<String>,
    pub changed_plans: Option<Vec<ChangedPlan>>,
}

pub async fn bulk_update_plans(db: &Db, updates: Vec<PlanBulkUpdate>) -> BulkUpdateResult {
    let mut updated_count = 0;
    let mut errors = Vec::new();
    let mut changed_plans = Vec::new();
    let result = async {
        let mut tx = db.pool().begin().await?;
        for update in &updates {
            let Some(plan_id) = update.plan_id.filter(|id| *id != 0) else {
                errors.push(fa("admin_plans.bulk_id_missing").to_string());
                continue;
            };
            let Some(plan) = fetch_model::<Plan>(db, &mut tx, "WHERE id = ?", vec![plan_id.into()]).await?
            else {
                errors.push(fa_with("admin_plans.bulk_not_found", &[("plan_id", &plan_id)]));
                continue;
            };
            let old_values = PlanValues {
                price: Some(plan.price),
                storage: Some(plan.storage),
                duration: Some(plan.duration),
                ip_limit: Some(plan.ip_limit),
            };
            let mut new_values = PlanValues {
                price: None,
                storage: None,
                duration: None,
                ip_limit: None,
            };
            let mut set: Vec<(&str, SqlValue)> = Vec::new();
            if let Some(price) = update.price.filter(|p| *p != plan.price) {
                set.push(("price", price.into()));
                new_values.price = Some(price);
            }
            if let Some(storage) = update.storage.filter(|s| *s != plan.storage) {
                set.push(("storage", storage.into()));
                new_values.storage = Some(storage);
            }
            if let Some(duration) = update.duration.filter(|d| *d != plan.duration) {
                set.push(("duration", duration.into()));
                new_values.duration = Some(duration);
            }
            if let Some(ip_limit) = update.ip_limit.filter(|i| *i != plan.ip_limit) {
                set.push(("ip_limit", ip_limit.into()));
                new_values.ip_limit = Some(ip_limit);
            }
            if !set.is_empty() {
                db::update::<Plan>(db, &mut tx, set, "WHERE id = ?", vec![plan_id.into()]).await?;
                updated_count += 1;
                changed_plans.push(ChangedPlan {
                    plan_id,
                    old_values,
                    new_values,
                });
            }
        }
        tx.commit().await
    }
    .await;
    match result {
        Ok(()) => BulkUpdateResult {
            success: true,
            updated_count,
            errors,
            changed_plans: Some(changed_plans),
        },
        Err(err) => BulkUpdateResult {
            success: false,
            updated_count,
            errors: vec![fa_with("admin_plans.bulk_failed", &[("error", &err)])],
            changed_plans: None,
        },
    }
}

pub async fn delete_plan(db: &Db, plan_id: impl IntArg) {
    let Some(plan_id) = plan_id.as_int() else {
        return;
    };
    let result = async {
        let mut tx = db.pool().begin().await?;
        let deleted = db::delete::<Plan>(db, &mut tx, "WHERE id = ?", vec![plan_id.into()]).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(deleted)
    }
    .await;
    match result {
        Ok(0) => tracing::debug!("Plan not found plan_id={plan_id}"),
        Ok(_) => tracing::debug!("Plan deleted plan_id={plan_id}"),
        Err(err) => tracing::error!("Plan delete failed: {err}"),
    }
}

pub async fn get_plan(db: &Db, plan_id: impl IntArg) -> Option<Plan> {
    let plan_id = plan_id.as_int()?;
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<Plan>(db, &mut conn, "WHERE id = ?", vec![plan_id.into()]).await
    }
    .await;
    result.unwrap_or_else(|err| {
        tracing::error!("Failed to get plan: {err}");
        None
    })
}

pub async fn get_plan_by_volume_for_display(db: &Db, gb: f64, panel_code: impl IntArg) -> Option<Plan> {
    let panel_code = panel_code.as_int()?;
    let tolerance = 0.001;
    let base = "plans.storage >= ? AND plans.storage <= ? AND plans.panel_code = ?";
    let binds = || -> Vec<SqlValue> {
        vec![
            (gb - tolerance).into(),
            (gb + tolerance).into(),
            panel_code.into(),
        ]
    };
    let result = async {
        let mut conn = db.pool().acquire().await?;
        let mut fair = binds();
        fair.extend([SqlValue::from("fair_usage"), SqlValue::from("fair")]);
        let tail = format!("WHERE {base} AND plans.plan_type IN (?, ?)");
        if let Some(plan) = fetch_model::<Plan>(db, &mut conn, &tail, fair).await? {
            return Ok(Some(plan));
        }
        let mut volume = binds();
        volume.push("volume".into());
        let tail = format!("WHERE {base} AND plans.plan_type = ?");
        if let Some(plan) = fetch_model::<Plan>(db, &mut conn, &tail, volume).await? {
            return Ok(Some(plan));
        }
        fetch_model::<Plan>(db, &mut conn, &format!("WHERE {base}"), binds()).await
    }
    .await;
    result.unwrap_or_else(|err: sqlx::Error| {
        tracing::error!("Plan operation failed: {err}");
        None
    })
}
