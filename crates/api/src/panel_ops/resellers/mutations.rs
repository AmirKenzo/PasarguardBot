use pgb_core::Db;
use pgb_domain::db::{self as dbx, ColKind, DbResult, Model, SqlValue, fetch_model};
use pgb_domain::models::{DiscountCode, Plan, ResellerPlan};
use pgb_domain::repo::discount_codes::forget_user_uses;
use pgb_domain::repo::panels as panels_repo;
use serde_json::{Map, Value, json};

use super::audit;
use crate::auth::panel::PanelActor;

fn sql_value(kind: ColKind, value: &Value) -> SqlValue {
    match kind {
        ColKind::Int => SqlValue::Int(match value {
            Value::Bool(flag) => Some(i64::from(*flag)),
            Value::Number(number) => number
                .as_i64()
                .or_else(|| number.as_f64().map(|float| float.trunc() as i64)),
            _ => None,
        }),
        ColKind::Float => SqlValue::Float(value.as_f64()),
        ColKind::Bool => SqlValue::Bool(value.as_bool()),
        _ => SqlValue::Text(match value {
            Value::Null => None,
            Value::String(text) => Some(text.clone()),
            other => Some(other.to_string()),
        }),
    }
}

fn columns<M: Model>(values: &Map<String, Value>) -> Vec<(&str, SqlValue)> {
    values
        .iter()
        .filter_map(|(key, value)| M::column_kind(key).map(|kind| (key.as_str(), sql_value(kind, value))))
        .collect()
}

async fn insert_row<M: Model>(db: &Db, values: &Map<String, Value>) -> DbResult<i64> {
    let mut tx = db.pool().begin().await?;
    let id = dbx::insert::<M>(db, &mut tx, columns::<M>(values)).await?;
    tx.commit().await?;
    id.ok_or(sqlx::Error::RowNotFound)
}

async fn update_row<M: Model>(
    db: &Db,
    values: &Map<String, Value>,
    tail: &str,
    binds: Vec<SqlValue>,
) -> DbResult<u64> {
    let mut tx = db.pool().begin().await?;
    let changed = dbx::update::<M>(db, &mut tx, columns::<M>(values), tail, binds).await?;
    tx.commit().await?;
    Ok(changed)
}

async fn delete_rows<M: Model>(db: &Db, tail: &str, binds: Vec<SqlValue>) -> DbResult<u64> {
    let mut tx = db.pool().begin().await?;
    let removed = dbx::delete::<M>(db, &mut tx, tail, binds).await?;
    tx.commit().await?;
    Ok(removed)
}

fn detail(pairs: Value) -> Option<Map<String, Value>> {
    match pairs {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

pub async fn update_panel_feature_settings(
    db: &Db,
    actor: &PanelActor,
    code: i64,
    feature: Map<String, Value>,
) -> anyhow::Result<()> {
    panels_repo::update_panel(db, code, vec![("feature_settings", Value::Object(feature))]).await?;
    audit::record(
        db,
        actor,
        "panel_update",
        Some("panel"),
        Some(code.to_string()),
        detail(json!({ "fields": ["feature_settings"] })),
    )
    .await;
    Ok(())
}

pub async fn upsert_plan(
    db: &Db,
    actor: &PanelActor,
    plan_id: Option<i64>,
    values: Map<String, Value>,
) -> anyhow::Result<i64> {
    let Some(plan_id) = plan_id else {
        let new_id = insert_row::<Plan>(db, &values).await?;
        audit::record(
            db,
            actor,
            "plan_create",
            Some("plan"),
            Some(new_id.to_string()),
            Some(values),
        )
        .await;
        return Ok(new_id);
    };
    update_row::<Plan>(db, &values, "WHERE id = ?", vec![plan_id.into()]).await?;
    audit::record(
        db,
        actor,
        "plan_update",
        Some("plan"),
        Some(plan_id.to_string()),
        Some(values),
    )
    .await;
    Ok(plan_id)
}

pub async fn delete_plan(db: &Db, actor: &PanelActor, plan_id: i64) -> anyhow::Result<bool> {
    if delete_rows::<Plan>(db, "WHERE id = ?", vec![plan_id.into()]).await? == 0 {
        return Ok(false);
    }
    audit::record(
        db,
        actor,
        "plan_delete",
        Some("plan"),
        Some(plan_id.to_string()),
        None,
    )
    .await;
    Ok(true)
}

pub async fn upsert_reseller_plan(
    db: &Db,
    actor: &PanelActor,
    plan_id: Option<i64>,
    values: Map<String, Value>,
) -> anyhow::Result<i64> {
    let Some(plan_id) = plan_id else {
        let new_id = insert_row::<ResellerPlan>(db, &values).await?;
        audit::record(
            db,
            actor,
            "reseller_plan_create",
            Some("reseller_plan"),
            Some(new_id.to_string()),
            Some(values),
        )
        .await;
        return Ok(new_id);
    };
    update_row::<ResellerPlan>(db, &values, "WHERE id = ?", vec![plan_id.into()]).await?;
    audit::record(
        db,
        actor,
        "reseller_plan_update",
        Some("reseller_plan"),
        Some(plan_id.to_string()),
        Some(values),
    )
    .await;
    Ok(plan_id)
}

pub async fn delete_reseller_plan(db: &Db, actor: &PanelActor, plan_id: i64) -> anyhow::Result<bool> {
    if delete_rows::<ResellerPlan>(db, "WHERE id = ?", vec![plan_id.into()]).await? == 0 {
        return Ok(false);
    }
    audit::record(
        db,
        actor,
        "reseller_plan_delete",
        Some("reseller_plan"),
        Some(plan_id.to_string()),
        None,
    )
    .await;
    Ok(true)
}

pub async fn upsert_discount(
    db: &Db,
    actor: &PanelActor,
    code_id: Option<i64>,
    values: Map<String, Value>,
) -> anyhow::Result<Option<i64>> {
    let Some(code_id) = code_id else {
        let code = values.get("code").and_then(Value::as_str).unwrap_or("");
        let existing = {
            let mut conn = db.pool().acquire().await?;
            fetch_model::<DiscountCode>(db, &mut conn, "WHERE code = ?", vec![code.into()]).await?
        };
        if existing.is_some() {
            return Ok(None);
        }
        let new_id = insert_row::<DiscountCode>(db, &values).await?;
        audit::record(
            db,
            actor,
            "discount_create",
            Some("discount"),
            Some(new_id.to_string()),
            Some(values),
        )
        .await;
        return Ok(Some(new_id));
    };
    update_row::<DiscountCode>(db, &values, "WHERE id = ?", vec![code_id.into()]).await?;
    audit::record(
        db,
        actor,
        "discount_update",
        Some("discount"),
        Some(code_id.to_string()),
        Some(values),
    )
    .await;
    Ok(Some(code_id))
}

pub async fn delete_discount(db: &Db, actor: &PanelActor, code_id: i64) -> anyhow::Result<bool> {
    let mut tx = db.pool().begin().await?;
    if dbx::delete::<DiscountCode>(db, &mut tx, "WHERE id = ?", vec![code_id.into()]).await? == 0 {
        return Ok(false);
    }
    forget_user_uses(db, &mut tx, code_id).await?;
    tx.commit().await?;
    audit::record(
        db,
        actor,
        "discount_delete",
        Some("discount"),
        Some(code_id.to_string()),
        None,
    )
    .await;
    Ok(true)
}
