use pgb_core::i18n::{fa, fa_with};
use std::collections::BTreeSet;

use pgb_core::Db;
use serde_json::Value;

use crate::db::{self, Model, SqlValue, fetch_model, fetch_models};
use crate::models::ResellerPlan;
use crate::repo::reseller_accounts::count_accounts_by_plan;

fn msg_plan_in_use(linked: i64) -> String {
    fa_with("reseller_plans.in_use", &[("linked", &linked)])
}

fn insert_defaults() -> Vec<(&'static str, SqlValue)> {
    vec![
        ("pricing_mode", "fixed".into()),
        ("price", 0.0.into()),
        ("unit_price", 0.0.into()),
        ("min_volume", 0.0.into()),
        ("max_volume", 0.0.into()),
        ("volume_step", 1.0.into()),
        ("data_limit", 0i64.into()),
        ("max_users", 0i64.into()),
        ("duration", 0i64.into()),
        ("enable", true.into()),
        ("addon_day_price", 0.0.into()),
        ("addon_gb_price", 0.0.into()),
        ("addon_user_price", 0.0.into()),
    ]
}

pub async fn add_plan(db: &Db, values: Vec<(&str, SqlValue)>) -> anyhow::Result<Option<ResellerPlan>> {
    if let Some((key, _)) = values
        .iter()
        .find(|(key, _)| ResellerPlan::column_kind(key).is_none())
    {
        anyhow::bail!("'{key}' is an invalid keyword argument for ResellerPlan");
    }
    let mut values = values;
    for (name, value) in insert_defaults() {
        if !values.iter().any(|(key, _)| *key == name) {
            values.push((name, value));
        }
    }
    let result = async {
        let mut tx = db.pool().begin().await?;
        let id = db::insert::<ResellerPlan>(db, &mut tx, values).await?;
        let plan = fetch_model::<ResellerPlan>(db, &mut tx, "WHERE id = ?", vec![id.into()])
            .await?
            .ok_or(sqlx::Error::RowNotFound)?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(plan)
    };
    match result.await {
        Ok(plan) => Ok(Some(plan)),
        Err(err) => {
            tracing::error!("Failed to add reseller plan: {err}");
            Ok(None)
        }
    }
}

pub async fn get_plan(db: &Db, plan_id: i64) -> Option<ResellerPlan> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<ResellerPlan>(db, &mut conn, "WHERE id = ?", vec![plan_id.into()]).await
    };
    match result.await {
        Ok(plan) => plan,
        Err(err) => {
            tracing::error!("Failed to get reseller plan: {err}");
            None
        }
    }
}

pub async fn get_all_plans(db: &Db, panel_code: Option<i64>, enabled_only: bool) -> Vec<ResellerPlan> {
    let mut filters = Vec::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    if let Some(code) = panel_code {
        filters.push("panel_code = ?");
        binds.push(code.into());
    }
    if enabled_only {
        filters.push("enable = ?");
        binds.push(true.into());
    }
    let tail = if filters.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", filters.join(" AND "))
    };
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<ResellerPlan>(db, &mut conn, &tail, binds).await
    };
    match result.await {
        Ok(plans) => plans,
        Err(err) => {
            tracing::error!("Failed to list reseller plans: {err}");
            Vec::new()
        }
    }
}

pub async fn get_panels_with_plans(db: &Db, enabled_only: bool) -> Vec<i64> {
    let codes: BTreeSet<i64> = get_all_plans(db, None, enabled_only)
        .await
        .into_iter()
        .map(|plan| plan.panel_code)
        .collect();
    codes.into_iter().collect()
}

pub async fn update_plan(db: &Db, plan_id: i64, values: Vec<(&str, SqlValue)>) -> bool {
    let result = async {
        let mut tx = db.pool().begin().await?;
        if fetch_model::<ResellerPlan>(db, &mut tx, "WHERE id = ?", vec![plan_id.into()])
            .await?
            .is_none()
        {
            return Ok(false);
        }
        let set: Vec<_> = values
            .into_iter()
            .filter(|(key, _)| ResellerPlan::column_kind(key).is_some())
            .collect();
        db::update::<ResellerPlan>(db, &mut tx, set, "WHERE id = ?", vec![plan_id.into()]).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(true)
    };
    match result.await {
        Ok(done) => done,
        Err(err) => {
            tracing::error!("Failed to update reseller plan: {err}");
            false
        }
    }
}

pub async fn delete_plan(db: &Db, plan_id: i64) -> (bool, String) {
    let linked = count_accounts_by_plan(db, plan_id).await;
    if linked > 0 {
        return (false, msg_plan_in_use(linked));
    }
    let result = async {
        let mut tx = db.pool().begin().await?;
        let deleted = db::delete::<ResellerPlan>(db, &mut tx, "WHERE id = ?", vec![plan_id.into()]).await?;
        if deleted == 0 {
            return Ok(false);
        }
        tx.commit().await?;
        Ok::<_, sqlx::Error>(true)
    };
    match result.await {
        Ok(true) => (true, fa("api_plans.deleted").into()),
        Ok(false) => (false, fa("reseller_plans.not_found").into()),
        Err(err) => {
            tracing::error!("Failed to delete reseller plan: {err}");
            (false, fa("reseller_plans.delete_failed").into())
        }
    }
}

pub fn parse_json_field(raw: Option<&str>) -> Option<Value> {
    serde_json::from_str(raw.filter(|text| !text.is_empty())?).ok()
}
