use std::collections::HashMap;

use pgb_core::Db;
use pgb_core::time::now_secs;
use sqlx::AnyConnection;

use crate::db::{
    self, DbResult, Model, SqlValue, fetch_model, fetch_models, for_update, get_opt_i64_at,
    get_opt_string_at, int_aggregate,
};
use crate::models::Transaction;
use crate::models::enums::TransactionStatus;
use crate::repo::wallet_ledger::{self, Change, Reason};

const APPROVED: &str = "approved";
const REJECTED: &str = "rejected";
const PENDING: &str = "pending";

const PROCESSED_AT: &str = "COALESCE(transactions.completed_at, transactions.created_at)";

pub async fn create(
    db: &Db,
    user_id: i64,
    amount: i64,
    method: &str,
    status: &str,
    message_id: Option<i64>,
    message_chat_id: Option<i64>,
) -> DbResult<Transaction> {
    let message = (message_id, message_chat_id);
    let mut tx = db.pool().begin().await?;
    let row = insert(db, &mut tx, user_id, amount, method, status, message).await?;
    tx.commit().await?;
    Ok(row)
}

pub(crate) async fn insert(
    db: &Db,
    conn: &mut AnyConnection,
    user_id: i64,
    amount: i64,
    method: &str,
    status: &str,
    (message_id, message_chat_id): (Option<i64>, Option<i64>),
) -> DbResult<Transaction> {
    let now = now_secs();
    let completed_at = (status == APPROVED || status == REJECTED).then_some(now);
    let id = db::insert::<Transaction>(
        db,
        conn,
        vec![
            ("user_id", user_id.into()),
            ("amount", amount.into()),
            ("method", method.into()),
            ("status", status.into()),
            ("created_at", now.into()),
            ("completed_at", completed_at.into()),
            ("message_id", message_id.into()),
            ("message_chat_id", message_chat_id.into()),
        ],
    )
    .await?
    .ok_or(sqlx::Error::RowNotFound)?;
    fetch_model::<Transaction>(db, conn, "WHERE id = ?", vec![id.into()])
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn get(db: &Db, tx_id: i64) -> DbResult<Option<Transaction>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<Transaction>(db, &mut conn, "WHERE id = ?", vec![tx_id.into()]).await
}

pub async fn update(db: &Db, tx_id: i64, values: Vec<(&str, SqlValue)>) -> DbResult<Option<Transaction>> {
    let mut tx = db.pool().begin().await?;
    if fetch_model::<Transaction>(db, &mut tx, "WHERE id = ?", vec![tx_id.into()])
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let set: Vec<_> = values
        .into_iter()
        .filter(|(key, _)| Transaction::column_kind(key).is_some())
        .collect();
    db::update::<Transaction>(db, &mut tx, set, "WHERE id = ?", vec![tx_id.into()]).await?;
    let row = fetch_model::<Transaction>(db, &mut tx, "WHERE id = ?", vec![tx_id.into()]).await?;
    tx.commit().await?;
    Ok(row)
}

pub fn calculate_payment_bonus(amount: i64, bonus_enabled: bool, bonus_percent: i64) -> i64 {
    if !bonus_enabled || bonus_percent <= 0 {
        return 0;
    }
    ((amount * bonus_percent) as f64 / 100.0).trunc() as i64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ManualApproval {
    pub new_balance: i64,
    pub bonus: i64,
    pub total: i64,
    pub completed_at: i64,
}

pub async fn approve_manual(
    db: &Db,
    tx: &Transaction,
    bonus_enabled: bool,
    bonus_percent: i64,
) -> DbResult<Option<ManualApproval>> {
    if tx.status != TransactionStatus::Pending {
        return Ok(None);
    }
    let bonus = calculate_payment_bonus(tx.amount, bonus_enabled, bonus_percent);
    let total = tx.amount + bonus;
    let now = now_secs();
    let lock = for_update(db.dialect());
    let mut session = db.pool().begin().await?;
    let tail = format!("WHERE id = ?{lock}");
    let locked = fetch_model::<Transaction>(db, &mut session, &tail, vec![tx.id.into()]).await?;
    if !locked.is_some_and(|row| row.status == TransactionStatus::Pending) {
        return Ok(None);
    }
    let Some(new_balance) = wallet_ledger::shift(
        db,
        &mut session,
        tx.user_id,
        total,
        &Change::new(Reason::TopupCard).about("transaction", tx.id),
    )
    .await?
    else {
        return Ok(None);
    };
    db::update::<Transaction>(
        db,
        &mut session,
        vec![
            ("status", APPROVED.into()),
            ("completed_at", now.into()),
            ("auto_approve_at", SqlValue::null_int()),
            ("auto_approve_rule_id", SqlValue::null_int()),
        ],
        "WHERE id = ?",
        vec![tx.id.into()],
    )
    .await?;
    session.commit().await?;
    Ok(Some(ManualApproval {
        new_balance,
        bonus,
        total,
        completed_at: now,
    }))
}

pub async fn get_pending_manual_due_auto_approve(db: &Db, now: i64) -> DbResult<Vec<Transaction>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<Transaction>(
        db,
        &mut conn,
        "WHERE method = ? AND status = ? AND auto_approve_at IS NOT NULL AND auto_approve_at <= ?",
        vec!["manual".into(), PENDING.into(), now.into()],
    )
    .await
}

pub async fn count_user_transactions(
    db: &Db,
    user_id: i64,
    status: Option<&str>,
    method: Option<&str>,
) -> DbResult<i64> {
    let mut sql = "SELECT COUNT(*) FROM transactions WHERE transactions.user_id = ?".to_string();
    let mut binds = vec![SqlValue::from(user_id)];
    if let Some(status) = status.filter(|s| !s.is_empty()) {
        sql.push_str(" AND transactions.status = ?");
        binds.push(status.into());
    }
    if let Some(method) = method.filter(|m| !m.is_empty()) {
        sql.push_str(" AND transactions.method = ?");
        binds.push(method.into());
    }
    let mut conn = db.pool().acquire().await?;
    Ok(db::fetch_int(db, &mut conn, &sql, binds).await?.unwrap_or(0))
}

pub async fn exists_recent_approved(
    db: &Db,
    user_id: i64,
    method: &str,
    amount: i64,
    since_ts: i64,
) -> DbResult<bool> {
    let mut conn = db.pool().acquire().await?;
    let count = db::fetch_int(
        db,
        &mut conn,
        "SELECT COUNT(*) FROM transactions WHERE transactions.user_id = ? AND transactions.method = ? \
             AND transactions.amount = ? AND transactions.status = ? AND transactions.created_at >= ?",
        vec![
            user_id.into(),
            method.into(),
            amount.into(),
            APPROVED.into(),
            since_ts.into(),
        ],
    )
    .await?
    .unwrap_or(0);
    Ok(count > 0)
}

pub async fn count_user_transactions_by_method_status(
    db: &Db,
    user_id: i64,
) -> DbResult<HashMap<(Option<String>, Option<String>), i64>> {
    let rows = sqlx::query(&db.sql(
        "SELECT transactions.method, transactions.status, COUNT(*) FROM transactions \
         WHERE transactions.user_id = ? GROUP BY transactions.method, transactions.status",
    ))
    .bind(user_id)
    .fetch_all(db.pool())
    .await?;
    let mut out = HashMap::new();
    for row in &rows {
        out.insert(
            (get_opt_string_at(row, 0)?, get_opt_string_at(row, 1)?),
            get_opt_i64_at(row, 2)?.unwrap_or(0),
        );
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct PendingSummary {
    pub count: i64,
    pub amount: i64,
}

pub async fn get_pending_manual_summary(db: &Db) -> DbResult<PendingSummary> {
    let sql = format!(
        "SELECT COUNT(*), {} FROM transactions WHERE transactions.method = ? AND transactions.status = ?",
        int_aggregate(db.dialect(), "SUM(transactions.amount)")
    );
    let row = sqlx::query(&db.sql(&sql))
        .bind("manual")
        .bind(PENDING)
        .fetch_one(db.pool())
        .await?;
    Ok(PendingSummary {
        count: get_opt_i64_at(&row, 0)?.unwrap_or(0),
        amount: get_opt_i64_at(&row, 1)?.unwrap_or(0),
    })
}

pub async fn get_breakdown(db: &Db, start_ts: i64, end_ts: Option<i64>) -> DbResult<Vec<(String, i64)>> {
    let dialect = db.dialect();
    let specs: [(&str, &str, &str); 6] = [
        ("manual", APPROVED, PROCESSED_AT),
        ("manual", REJECTED, PROCESSED_AT),
        ("manual", PENDING, "transactions.created_at"),
        ("auto", APPROVED, PROCESSED_AT),
        ("auto", REJECTED, PROCESSED_AT),
        ("auto", PENDING, "transactions.created_at"),
    ];
    let mut cols = Vec::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    let mut keys = Vec::new();
    for (method, status, time_col) in specs {
        let mut cond = format!("transactions.method = ? AND transactions.status = ? AND {time_col} >= ?");
        let mut cond_binds = vec![SqlValue::from(method), SqlValue::from(status), start_ts.into()];
        if let Some(end) = end_ts {
            cond.push_str(&format!(" AND {time_col} < ?"));
            cond_binds.push(end.into());
        }
        let key = format!("{method}_{}", status.to_lowercase());
        cols.push(int_aggregate(
            dialect,
            &format!("SUM(CASE WHEN {cond} THEN 1 ELSE 0 END)"),
        ));
        cols.push(int_aggregate(
            dialect,
            &format!("SUM(CASE WHEN {cond} THEN transactions.amount ELSE 0 END)"),
        ));
        binds.extend(cond_binds.clone());
        binds.extend(cond_binds);
        keys.push(format!("{key}_count"));
        keys.push(format!("{key}_sum"));
    }
    let pending = "transactions.method = ? AND transactions.status = ?";
    cols.push(int_aggregate(
        dialect,
        &format!("SUM(CASE WHEN {pending} THEN 1 ELSE 0 END)"),
    ));
    cols.push(int_aggregate(
        dialect,
        &format!("SUM(CASE WHEN {pending} THEN transactions.amount ELSE 0 END)"),
    ));
    for _ in 0..2 {
        binds.extend([SqlValue::from("manual"), SqlValue::from(PENDING)]);
    }
    keys.push("manual_pending_total_count".into());
    keys.push("manual_pending_total_sum".into());
    let sql = format!("SELECT {} FROM transactions", cols.join(", "));
    let row = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_one(db.pool())
        .await?;
    keys.into_iter()
        .enumerate()
        .map(|(index, key)| Ok((key, get_opt_i64_at(&row, index)?.unwrap_or(0))))
        .collect()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct TransactionStats {
    pub manual_approved: i64,
    pub auto_approved: i64,
    pub rejected: i64,
    pub sales_total: i64,
    pub sales_today: i64,
    pub sales_yesterday: i64,
    pub sales_week: i64,
    pub sales_month: i64,
    pub sales_2_days_ago: i64,
    pub sales_3_days_ago: i64,
    pub customers_count: i64,
}

pub async fn get_stats(
    db: &Db,
    today_ts: i64,
    yesterday_ts: i64,
    week_ts: i64,
    month_ts: i64,
    two_days_ago_ts: Option<i64>,
    three_days_ago_ts: Option<i64>,
) -> DbResult<TransactionStats> {
    let dialect = db.dialect();
    let approved = "transactions.status = ?";
    let count = |cond: &str| int_aggregate(dialect, &format!("SUM(CASE WHEN {cond} THEN 1 ELSE 0 END)"));
    let amount = |cond: &str| {
        int_aggregate(
            dialect,
            &format!("SUM(CASE WHEN {cond} THEN transactions.amount ELSE 0 END)"),
        )
    };
    let window = format!("{approved} AND transactions.created_at >= ? AND transactions.created_at < ?");
    let mut cols = vec![
        count(&format!("{approved} AND transactions.method = ?")),
        count(&format!("{approved} AND transactions.method = ?")),
        count("transactions.status = ?"),
        amount(approved),
        amount(&format!("{approved} AND transactions.created_at >= ?")),
        amount(&window),
        amount(&window),
        amount(&window),
    ];
    let mut binds: Vec<SqlValue> = vec![
        APPROVED.into(),
        "manual".into(),
        APPROVED.into(),
        "auto".into(),
        REJECTED.into(),
        APPROVED.into(),
        APPROVED.into(),
        today_ts.into(),
        APPROVED.into(),
        yesterday_ts.into(),
        today_ts.into(),
        APPROVED.into(),
        week_ts.into(),
        today_ts.into(),
        APPROVED.into(),
        month_ts.into(),
        today_ts.into(),
    ];
    let extra = match (two_days_ago_ts, three_days_ago_ts) {
        (Some(two), Some(three)) => {
            cols.push(amount(&window));
            cols.push(amount(&window));
            binds.extend([
                SqlValue::from(APPROVED),
                two.into(),
                yesterday_ts.into(),
                APPROVED.into(),
                three.into(),
                two.into(),
            ]);
            true
        }
        _ => false,
    };
    let sql = format!("SELECT {} FROM transactions", cols.join(", "));
    let row = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_one(db.pool())
        .await?;
    let at = |index| get_opt_i64_at(&row, index).map(|value| value.unwrap_or(0));
    let mut stats = TransactionStats {
        manual_approved: at(0)?,
        auto_approved: at(1)?,
        rejected: at(2)?,
        sales_total: at(3)?,
        sales_today: at(4)?,
        sales_yesterday: at(5)?,
        sales_week: at(6)?,
        sales_month: at(7)?,
        ..TransactionStats::default()
    };
    if extra {
        stats.sales_2_days_ago = at(8)?;
        stats.sales_3_days_ago = at(9)?;
    }
    let mut conn = db.pool().acquire().await?;
    stats.customers_count = db::fetch_int(
        db,
        &mut conn,
        "SELECT COUNT(DISTINCT transactions.user_id) FROM transactions WHERE transactions.status = ?",
        vec![APPROVED.into()],
    )
    .await?
    .unwrap_or(0);
    Ok(stats)
}

pub async fn get_user_all_transactions(
    db: &Db,
    user_id: i64,
    limit: Option<i64>,
) -> DbResult<Vec<Transaction>> {
    let mut tail = "WHERE user_id = ? ORDER BY created_at DESC".to_string();
    let mut binds = vec![SqlValue::from(user_id)];
    if let Some(limit) = limit {
        tail.push_str(" LIMIT ?");
        binds.push(limit.into());
    }
    let mut conn = db.pool().acquire().await?;
    fetch_models::<Transaction>(db, &mut conn, &tail, binds).await
}

pub async fn get_user_transaction_by_id(db: &Db, user_id: i64, tx_id: i64) -> DbResult<Option<Transaction>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<Transaction>(
        db,
        &mut conn,
        "WHERE user_id = ? AND id = ?",
        vec![user_id.into(), tx_id.into()],
    )
    .await
}
