use pgb_core::Db;
use pgb_core::time::now_secs;
use rand::Rng;

use crate::db::{
    self, DbResult, SqlValue, fetch_model, fetch_models, for_update, get_opt_i64_at, get_opt_string_at,
    int_aggregate, placeholders,
};
use crate::models::IrGatewayPayment;
use crate::repo::cryptopayments::shared::{column_values, fetch_one_or_none, is_integrity_error};
use crate::repo::wallet_ledger::{self, Change, Reason};

pub const OPEN_STATUSES: [&str; 1] = ["pending"];
pub const FAILED_STATUSES: [&str; 3] = ["failed", "canceled", "expired"];
pub const LOCAL_EXPIRY_SECONDS: i64 = 30 * 60;
const ID_MIN: i64 = 100_000_000_000;
const ID_MAX: i64 = 999_999_999_999;

fn status_binds(statuses: &[&str]) -> Vec<SqlValue> {
    statuses.iter().map(|s| SqlValue::from(*s)).collect()
}

pub async fn create(
    db: &Db,
    gateway: &str,
    order_prefix: &str,
    user_id: i64,
    amount: i64,
    sandbox: bool,
    source: &str,
) -> anyhow::Result<IrGatewayPayment> {
    let mut last_error = None;
    for _ in 0..5 {
        let local_id = rand::rng().random_range(ID_MIN..=ID_MAX);
        let now = now_secs();
        let order_id = format!("{order_prefix}{local_id}");
        let attempt = async {
            let mut tx = db.pool().begin().await?;
            db::insert::<IrGatewayPayment>(
                db,
                &mut tx,
                vec![
                    ("id", local_id.into()),
                    ("gateway", gateway.into()),
                    ("order_id", order_id.as_str().into()),
                    ("user_id", user_id.into()),
                    ("amount", amount.into()),
                    ("sandbox", sandbox.into()),
                    ("source", source.into()),
                    ("status", "pending".into()),
                    ("created_at", now.into()),
                    ("updated_at", now.into()),
                ],
            )
            .await?;
            tx.commit().await
        };
        match attempt.await {
            Ok(()) => {
                return Ok(IrGatewayPayment {
                    id: local_id,
                    gateway: gateway.to_string(),
                    order_id,
                    authority: None,
                    user_id,
                    sandbox,
                    source: source.to_string(),
                    amount,
                    credited_amount: None,
                    status: "pending".into(),
                    ref_id: None,
                    card_pan: None,
                    message_id: None,
                    created_at: now,
                    updated_at: Some(now),
                    paid_at: None,
                });
            }
            Err(err) if is_integrity_error(&err) => last_error = Some(err),
            Err(err) => return Err(err.into()),
        }
    }
    anyhow::bail!(
        "Could not allocate a unique {gateway} order id: {}",
        last_error.map_or_else(|| "None".to_string(), |err| err.to_string())
    )
}

pub async fn get(db: &Db, local_id: i64) -> DbResult<Option<IrGatewayPayment>> {
    let mut conn = db.pool().acquire().await?;
    fetch_one_or_none::<IrGatewayPayment>(db, &mut conn, "WHERE id = ?", vec![local_id.into()]).await
}

pub async fn get_by_authority(db: &Db, gateway: &str, authority: &str) -> DbResult<Option<IrGatewayPayment>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<IrGatewayPayment>(
        db,
        &mut conn,
        "WHERE gateway = ? AND authority = ?",
        vec![gateway.into(), authority.into()],
    )
    .await
}

pub async fn get_for_user(db: &Db, local_id: i64, user_id: i64) -> DbResult<Option<IrGatewayPayment>> {
    let mut conn = db.pool().acquire().await?;
    fetch_one_or_none::<IrGatewayPayment>(
        db,
        &mut conn,
        "WHERE id = ? AND user_id = ?",
        vec![local_id.into(), user_id.into()],
    )
    .await
}

pub async fn update(
    db: &Db,
    local_id: i64,
    fields: Vec<(&str, SqlValue)>,
) -> DbResult<Option<IrGatewayPayment>> {
    let mut tx = db.pool().begin().await?;
    if fetch_one_or_none::<IrGatewayPayment>(db, &mut tx, "WHERE id = ?", vec![local_id.into()])
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let mut set: Vec<(&str, SqlValue)> = column_values::<IrGatewayPayment>(fields)
        .into_iter()
        .filter(|(key, _)| *key != "updated_at")
        .collect();
    set.push(("updated_at", now_secs().into()));
    db::update::<IrGatewayPayment>(db, &mut tx, set, "WHERE id = ?", vec![local_id.into()]).await?;
    let row = fetch_model::<IrGatewayPayment>(db, &mut tx, "WHERE id = ?", vec![local_id.into()]).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn close_if_open(db: &Db, local_id: i64, status: &str) -> DbResult<Option<IrGatewayPayment>> {
    let mut tx = db.pool().begin().await?;
    let tail = format!("WHERE id = ?{}", for_update(db.dialect()));
    let payment = fetch_one_or_none::<IrGatewayPayment>(db, &mut tx, &tail, vec![local_id.into()]).await?;
    let Some(payment) = payment.filter(|row| OPEN_STATUSES.contains(&row.status.as_str())) else {
        tx.commit().await?;
        return Ok(None);
    };
    let now = now_secs();
    db::update::<IrGatewayPayment>(
        db,
        &mut tx,
        vec![("status", status.into()), ("updated_at", now.into())],
        "WHERE id = ?",
        vec![local_id.into()],
    )
    .await?;
    tx.commit().await?;
    Ok(Some(IrGatewayPayment {
        status: status.to_string(),
        updated_at: Some(now),
        ..payment
    }))
}

pub async fn delete(db: &Db, local_id: i64) -> DbResult<()> {
    let mut tx = db.pool().begin().await?;
    if fetch_one_or_none::<IrGatewayPayment>(db, &mut tx, "WHERE id = ?", vec![local_id.into()])
        .await?
        .is_some()
    {
        db::delete::<IrGatewayPayment>(db, &mut tx, "WHERE id = ?", vec![local_id.into()]).await?;
        tx.commit().await?;
    }
    Ok(())
}

pub async fn count_open_for_user(db: &Db, user_id: i64) -> DbResult<i64> {
    let sql = format!(
        "SELECT COUNT(*) FROM ir_gateway_payments WHERE user_id = ? AND created_at >= ? AND status IN ({})",
        placeholders(OPEN_STATUSES.len())
    );
    let since = now_secs() - LOCAL_EXPIRY_SECONDS;
    let mut binds = vec![SqlValue::from(user_id), since.into()];
    binds.extend(status_binds(&OPEN_STATUSES));
    let mut conn = db.pool().acquire().await?;
    Ok(db::fetch_int(db, &mut conn, &sql, binds).await?.unwrap_or(0))
}

pub async fn list_open(db: &Db, limit: i64) -> DbResult<Vec<IrGatewayPayment>> {
    let tail = format!(
        "WHERE status IN ({}) AND authority IS NOT NULL ORDER BY updated_at ASC LIMIT ?",
        placeholders(OPEN_STATUSES.len())
    );
    let mut binds = status_binds(&OPEN_STATUSES);
    binds.push(limit.into());
    let mut conn = db.pool().acquire().await?;
    fetch_models::<IrGatewayPayment>(db, &mut conn, &tail, binds).await
}

pub async fn list_for_user(
    db: &Db,
    user_id: i64,
    gateway: Option<&str>,
    limit: Option<i64>,
) -> DbResult<Vec<IrGatewayPayment>> {
    let mut tail = "WHERE user_id = ? AND authority IS NOT NULL".to_string();
    let mut binds: Vec<SqlValue> = vec![user_id.into()];
    if let Some(gateway) = gateway {
        tail.push_str(" AND gateway = ?");
        binds.push(gateway.into());
    }
    tail.push_str(" ORDER BY created_at DESC");
    if let Some(limit) = limit {
        tail.push_str(" LIMIT ?");
        binds.push(limit.into());
    }
    let mut conn = db.pool().acquire().await?;
    fetch_models::<IrGatewayPayment>(db, &mut conn, &tail, binds).await
}

pub async fn count_for_user(db: &Db, user_id: i64) -> DbResult<i64> {
    let mut conn = db.pool().acquire().await?;
    Ok(db::fetch_int(
        db,
        &mut conn,
        "SELECT COUNT(*) FROM ir_gateway_payments WHERE user_id = ? AND authority IS NOT NULL",
        vec![user_id.into()],
    )
    .await?
    .unwrap_or(0))
}

pub async fn approve_and_credit(
    db: &Db,
    local_id: i64,
    total_amount: i64,
    ref_id: Option<&str>,
    card_pan: Option<&str>,
) -> Option<(IrGatewayPayment, i64)> {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let tail = format!("WHERE id = ?{}", for_update(db.dialect()));
        let payment =
            fetch_one_or_none::<IrGatewayPayment>(db, &mut tx, &tail, vec![local_id.into()]).await?;
        let Some(payment) = payment.filter(|row| OPEN_STATUSES.contains(&row.status.as_str())) else {
            tx.commit().await?;
            return DbResult::Ok(None);
        };
        let Some(balance) = wallet_ledger::lock_balance(db, &mut tx, payment.user_id).await? else {
            tx.commit().await?;
            return Ok(None);
        };
        let now = now_secs();
        let new_balance = balance + total_amount;
        let ledger_ref = match payment.gateway.as_str() {
            "" => "gateway",
            gateway => gateway,
        };
        wallet_ledger::set_balance(
            db,
            &mut tx,
            payment.user_id,
            balance,
            new_balance,
            &Change::new(Reason::TopupGateway).about(ledger_ref, local_id),
        )
        .await?;
        db::update::<IrGatewayPayment>(
            db,
            &mut tx,
            vec![
                ("status", "completed".into()),
                ("credited_amount", total_amount.into()),
                ("ref_id", ref_id.into()),
                ("card_pan", card_pan.into()),
                ("paid_at", now.into()),
                ("updated_at", now.into()),
            ],
            "WHERE id = ?",
            vec![local_id.into()],
        )
        .await?;
        tx.commit().await?;
        Ok(Some((
            IrGatewayPayment {
                status: "completed".into(),
                credited_amount: Some(total_amount),
                ref_id: ref_id.map(str::to_string),
                card_pan: card_pan.map(str::to_string),
                paid_at: Some(now),
                updated_at: Some(now),
                ..payment
            },
            new_balance,
        )))
    };
    match result.await {
        Ok(outcome) => outcome,
        Err(err) => {
            tracing::error!("IR gateway approve_and_credit failed for {local_id}: {err}");
            None
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct GatewayStats {
    pub paid_today: i64,
    pub amount_today: i64,
    pub open_payments: i64,
    pub failed_today: i64,
}

fn bucket<'a>(stats: &'a mut Vec<(String, GatewayStats)>, gateway: &str) -> &'a mut GatewayStats {
    let index = match stats.iter().position(|(name, _)| name == gateway) {
        Some(index) => index,
        None => {
            stats.push((gateway.to_string(), GatewayStats::default()));
            stats.len() - 1
        }
    };
    &mut stats[index].1
}

pub async fn ir_gateway_stats_since(db: &Db, since: i64) -> DbResult<Vec<(String, GatewayStats)>> {
    let mut stats = Vec::new();
    let mut conn = db.pool().acquire().await?;
    let sql = format!(
        "SELECT gateway, COUNT(*), {} FROM ir_gateway_payments WHERE status = ? AND paid_at >= ? GROUP BY gateway",
        int_aggregate(db.dialect(), "COALESCE(SUM(amount), 0)")
    );
    let rows = sqlx::query(&db.sql(&sql))
        .bind("completed")
        .bind(since)
        .fetch_all(&mut *conn)
        .await?;
    for row in &rows {
        let gateway = get_opt_string_at(row, 0)?.unwrap_or_else(|| "None".into());
        let entry = bucket(&mut stats, &gateway);
        entry.paid_today = get_opt_i64_at(row, 1)?.unwrap_or(0);
        entry.amount_today = get_opt_i64_at(row, 2)?.unwrap_or(0);
    }
    let sql = format!(
        "SELECT gateway, COUNT(*) FROM ir_gateway_payments WHERE status IN ({}) GROUP BY gateway",
        placeholders(OPEN_STATUSES.len())
    );
    let rows = db::bind_all(sqlx::query(&db.sql(&sql)), status_binds(&OPEN_STATUSES))
        .fetch_all(&mut *conn)
        .await?;
    for row in &rows {
        let gateway = get_opt_string_at(row, 0)?.unwrap_or_else(|| "None".into());
        bucket(&mut stats, &gateway).open_payments = get_opt_i64_at(row, 1)?.unwrap_or(0);
    }
    let sql = format!(
        "SELECT gateway, COUNT(*) FROM ir_gateway_payments WHERE status IN ({}) AND updated_at >= ? GROUP BY gateway",
        placeholders(FAILED_STATUSES.len())
    );
    let mut binds = status_binds(&FAILED_STATUSES);
    binds.push(since.into());
    let rows = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_all(&mut *conn)
        .await?;
    for row in &rows {
        let gateway = get_opt_string_at(row, 0)?.unwrap_or_else(|| "None".into());
        bucket(&mut stats, &gateway).failed_today = get_opt_i64_at(row, 1)?.unwrap_or(0);
    }
    Ok(stats)
}
