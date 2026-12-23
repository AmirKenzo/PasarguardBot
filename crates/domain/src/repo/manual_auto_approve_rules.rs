use std::collections::HashMap;

use pgb_core::Db;
use pgb_core::time::now_secs;

use crate::db::{
    self, DbResult, Model, SqlValue, fetch_model, fetch_models, get_opt_i64_at, get_opt_string_at,
};
use crate::models::{ManualAutoApproveRule, Transaction};

pub const WEBAPP_RECEIPT_TAG: &str = "#WebApp";

pub fn rule_range(rule: &ManualAutoApproveRule) -> String {
    let max_label = rule
        .max_successful_tx
        .map_or_else(|| "∞".to_string(), |max| max.to_string());
    format!("{}–{max_label}", rule.min_successful_tx)
}

pub fn count_matches(rule: &ManualAutoApproveRule, count: i64) -> bool {
    if count < rule.min_successful_tx {
        return false;
    }
    !rule.max_successful_tx.is_some_and(|max| count > max)
}

pub async fn get_all(db: &Db, active_only: bool) -> DbResult<Vec<ManualAutoApproveRule>> {
    let (tail, binds) = if active_only {
        (
            "WHERE is_active = ? ORDER BY sort_order ASC, id ASC",
            vec![SqlValue::from(true)],
        )
    } else {
        ("ORDER BY sort_order ASC, id ASC", vec![])
    };
    let mut conn = db.pool().acquire().await?;
    fetch_models::<ManualAutoApproveRule>(db, &mut conn, tail, binds).await
}

pub async fn get(db: &Db, rule_id: i64) -> DbResult<Option<ManualAutoApproveRule>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<ManualAutoApproveRule>(db, &mut conn, "WHERE id = ?", vec![rule_id.into()]).await
}

pub async fn create(
    db: &Db,
    min_successful_tx: i64,
    max_successful_tx: Option<i64>,
    auto_approve_delay_minutes: i64,
    is_active: bool,
    sort_order: Option<i64>,
) -> DbResult<ManualAutoApproveRule> {
    let mut tx = db.pool().begin().await?;
    let sort_order = match sort_order {
        Some(order) => order,
        None => {
            db::fetch_int(
                db,
                &mut tx,
                "SELECT MAX(sort_order) FROM manual_auto_approve_rules",
                vec![],
            )
            .await?
            .filter(|max| *max != 0)
            .unwrap_or(0)
                + 1
        }
    };
    let id = db::insert::<ManualAutoApproveRule>(
        db,
        &mut tx,
        vec![
            ("min_successful_tx", min_successful_tx.into()),
            ("max_successful_tx", max_successful_tx.into()),
            ("auto_approve_delay_minutes", auto_approve_delay_minutes.into()),
            ("is_active", is_active.into()),
            ("sort_order", sort_order.into()),
        ],
    )
    .await?;
    let rule = fetch_model::<ManualAutoApproveRule>(db, &mut tx, "WHERE id = ?", vec![id.into()])
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    tx.commit().await?;
    Ok(rule)
}

pub async fn update(
    db: &Db,
    rule_id: i64,
    values: Vec<(&str, SqlValue)>,
) -> DbResult<Option<ManualAutoApproveRule>> {
    let mut tx = db.pool().begin().await?;
    if fetch_model::<ManualAutoApproveRule>(db, &mut tx, "WHERE id = ?", vec![rule_id.into()])
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let set: Vec<_> = values
        .into_iter()
        .filter(|(key, _)| ManualAutoApproveRule::column_kind(key).is_some())
        .collect();
    db::update::<ManualAutoApproveRule>(db, &mut tx, set, "WHERE id = ?", vec![rule_id.into()]).await?;
    let rule =
        fetch_model::<ManualAutoApproveRule>(db, &mut tx, "WHERE id = ?", vec![rule_id.into()]).await?;
    tx.commit().await?;
    Ok(rule)
}

pub async fn delete(db: &Db, rule_id: i64) -> DbResult<bool> {
    let mut tx = db.pool().begin().await?;
    let deleted =
        db::delete::<ManualAutoApproveRule>(db, &mut tx, "WHERE id = ?", vec![rule_id.into()]).await?;
    if deleted == 0 {
        return Ok(false);
    }
    tx.commit().await?;
    Ok(true)
}

pub async fn swap_sort_order(db: &Db, rule_id_a: i64, rule_id_b: i64) -> DbResult<bool> {
    let mut tx = db.pool().begin().await?;
    let rules = fetch_models::<ManualAutoApproveRule>(
        db,
        &mut tx,
        "WHERE id IN (?, ?)",
        vec![rule_id_a.into(), rule_id_b.into()],
    )
    .await?;
    let find = |id: i64| rules.iter().find(|rule| rule.id == id);
    let (Some(a), Some(b)) = (find(rule_id_a), find(rule_id_b)) else {
        return Ok(false);
    };
    let (order_a, order_b) = (a.sort_order, b.sort_order);
    if rule_id_a != rule_id_b {
        db::update::<ManualAutoApproveRule>(
            db,
            &mut tx,
            vec![("sort_order", order_b.into())],
            "WHERE id = ?",
            vec![rule_id_a.into()],
        )
        .await?;
        db::update::<ManualAutoApproveRule>(
            db,
            &mut tx,
            vec![("sort_order", order_a.into())],
            "WHERE id = ?",
            vec![rule_id_b.into()],
        )
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

pub async fn renumber_sort_orders(db: &Db) -> DbResult<()> {
    let rules = get_all(db, false).await?;
    let mut tx = db.pool().begin().await?;
    for (index, rule) in rules.iter().enumerate() {
        db::update::<ManualAutoApproveRule>(
            db,
            &mut tx,
            vec![("sort_order", (index as i64).into())],
            "WHERE id = ?",
            vec![rule.id.into()],
        )
        .await?;
    }
    tx.commit().await
}

async fn count_user_transactions(
    db: &Db,
    user_id: i64,
    status: Option<&str>,
    method: Option<&str>,
) -> DbResult<i64> {
    let mut sql = "SELECT COUNT(*) FROM transactions WHERE user_id = ?".to_string();
    let mut binds = vec![SqlValue::from(user_id)];
    if let Some(status) = status.filter(|s| !s.is_empty()) {
        sql.push_str(" AND status = ?");
        binds.push(status.into());
    }
    if let Some(method) = method.filter(|m| !m.is_empty()) {
        sql.push_str(" AND method = ?");
        binds.push(method.into());
    }
    let mut conn = db.pool().acquire().await?;
    Ok(db::fetch_int(db, &mut conn, &sql, binds).await?.unwrap_or(0))
}

pub async fn match_for_user(db: &Db, user_id: i64) -> DbResult<Option<ManualAutoApproveRule>> {
    let count = count_user_transactions(db, user_id, Some("approved"), Some("manual")).await?;
    Ok(get_all(db, true)
        .await?
        .into_iter()
        .find(|rule| count_matches(rule, count)))
}

async fn update_transaction(
    db: &Db,
    tx_id: i64,
    approve_at: Option<i64>,
    rule_id: Option<i64>,
) -> DbResult<()> {
    let mut tx = db.pool().begin().await?;
    db::update::<Transaction>(
        db,
        &mut tx,
        vec![
            ("auto_approve_at", approve_at.into()),
            ("auto_approve_rule_id", rule_id.into()),
        ],
        "WHERE id = ?",
        vec![tx_id.into()],
    )
    .await?;
    tx.commit().await
}

pub async fn schedule_for_transaction(
    db: &Db,
    tx: &mut Transaction,
    manual_auto_confirm: Option<bool>,
    manual_only: bool,
) -> DbResult<Option<ManualAutoApproveRule>> {
    if manual_auto_confirm != Some(true) || manual_only {
        return Ok(None);
    }
    let Some(rule) = match_for_user(db, tx.user_id).await? else {
        return Ok(None);
    };
    if !rule.is_active || rule.auto_approve_delay_minutes <= 0 {
        return Ok(Some(rule));
    }
    let approve_at = now_secs() + rule.auto_approve_delay_minutes * 60;
    update_transaction(db, tx.id, Some(approve_at), Some(rule.id)).await?;
    tx.auto_approve_at = Some(approve_at);
    tx.auto_approve_rule_id = Some(rule.id);
    Ok(Some(rule))
}

pub async fn cancel_schedule(db: &Db, tx_id: i64) -> DbResult<()> {
    update_transaction(db, tx_id, None, None).await
}

pub fn is_webapp_receipt_log(text: Option<&str>) -> bool {
    text.filter(|t| !t.is_empty())
        .is_some_and(|t| t.split('\n').next().unwrap_or("").contains(WEBAPP_RECEIPT_TAG))
}

pub async fn count_user_transactions_by_method_status(
    db: &Db,
    user_id: i64,
) -> DbResult<HashMap<(Option<String>, Option<String>), i64>> {
    let sql = "SELECT method, status, COUNT(*) FROM transactions WHERE user_id = ? GROUP BY method, status";
    let rows = sqlx::query(&db.sql(sql))
        .bind(user_id)
        .fetch_all(db.pool())
        .await?;
    rows.iter()
        .map(|row| {
            Ok((
                (get_opt_string_at(row, 0)?, get_opt_string_at(row, 1)?),
                get_opt_i64_at(row, 2)?.unwrap_or(0),
            ))
        })
        .collect()
}
