use std::collections::HashMap;

use pgb_core::Db;
use serde_json::{Map, Value};

use crate::db::{
    self, DbResult, SqlValue, fetch_model, fetch_models, for_update, get_opt_i64_at, int_aggregate,
    placeholders,
};
use crate::models::{ResellerAccount, ResellerBillingSnapshot};
use crate::repo::reseller_events::{json_dumps_unicode, load_json_object};
use crate::repo::wallet_ledger::{self, Change, Reason};

pub const USAGE_CHARGED: &str = "charged";
pub const USAGE_DEBT: &str = "debt";
pub const USAGE_INSUFFICIENT: &str = "insufficient";
pub const USAGE_STALE: &str = "stale";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageChargeResult {
    pub status: &'static str,
    pub balance: Option<i64>,
}

impl UsageChargeResult {
    fn stale() -> Self {
        Self {
            status: USAGE_STALE,
            balance: None,
        }
    }
}

fn billing_change() -> Change {
    Change {
        ref_type: Some("reseller_account".into()),
        ..Change::new(Reason::ResellerBilling)
    }
}

fn json_int(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
            .unwrap_or(0),
        Some(Value::Bool(flag)) => i64::from(*flag),
        Some(Value::String(text)) if !text.is_empty() => text.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

pub async fn get_latest_snapshot(db: &Db, account_code: i64) -> Option<ResellerBillingSnapshot> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<ResellerBillingSnapshot>(
            db,
            &mut conn,
            "WHERE account_code = ? ORDER BY snapshot_at DESC LIMIT ?",
            vec![account_code.into(), 1i64.into()],
        )
        .await
    };
    match result.await {
        Ok(row) => row,
        Err(err) => {
            tracing::error!("Failed to get billing snapshot: {err}");
            None
        }
    }
}

pub async fn get_snapshots(
    db: &Db,
    account_code: i64,
    limit: i64,
    offset: i64,
) -> Vec<ResellerBillingSnapshot> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<ResellerBillingSnapshot>(
            db,
            &mut conn,
            "WHERE account_code = ? ORDER BY snapshot_at DESC LIMIT ? OFFSET ?",
            vec![account_code.into(), limit.into(), offset.into()],
        )
        .await
    };
    match result.await {
        Ok(rows) => rows,
        Err(err) => {
            tracing::error!("Failed to list billing snapshots: {err}");
            Vec::new()
        }
    }
}

pub async fn get_usage_totals(db: &Db, account_code: i64) -> (i64, i64) {
    let sql = format!(
        "SELECT COUNT(id), {} FROM reseller_billing_snapshots WHERE account_code = ?",
        int_aggregate(db.dialect(), "COALESCE(SUM(billed_amount), 0)")
    );
    let result = async {
        let row = sqlx::query(&db.sql(&sql))
            .bind(account_code)
            .fetch_one(db.pool())
            .await?;
        Ok::<_, sqlx::Error>((
            get_opt_i64_at(&row, 0)?.unwrap_or(0),
            get_opt_i64_at(&row, 1)?.unwrap_or(0),
        ))
    };
    match result.await {
        Ok(totals) => totals,
        Err(err) => {
            tracing::error!("Failed to sum billing snapshots: {err}");
            (0, 0)
        }
    }
}

pub async fn delete_snapshots_for_account(db: &Db, account_code: i64) -> bool {
    let result = async {
        let mut tx = db.pool().begin().await?;
        db::delete::<ResellerBillingSnapshot>(
            db,
            &mut tx,
            "WHERE account_code = ?",
            vec![account_code.into()],
        )
        .await?;
        tx.commit().await
    };
    match result.await {
        Ok(()) => true,
        Err(err) => {
            tracing::error!("Failed to delete billing snapshots: {err}");
            false
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn record_usage_charge(
    db: &Db,
    account_code: i64,
    baseline: Option<i64>,
    used_traffic: i64,
    used_bytes: i64,
    charge: i64,
    unit_price: f64,
    charged_at: i64,
    period_start: Option<i64>,
    allow_debt: bool,
) -> UsageChargeResult {
    let result: DbResult<UsageChargeResult> = async {
        let lock = for_update(db.dialect());
        let mut tx = db.pool().begin().await?;
        let tail = format!("WHERE code = ?{lock}");
        let account = fetch_model::<ResellerAccount>(db, &mut tx, &tail, vec![account_code.into()]).await?;
        let Some(account) = account.filter(|account| account.billed_traffic == baseline) else {
            return Ok(UsageChargeResult::stale());
        };
        let Some(balance) = wallet_ledger::lock_balance(db, &mut tx, account.telegram_id).await? else {
            return Ok(UsageChargeResult::stale());
        };
        let is_debt = balance < charge;
        if is_debt && !allow_debt {
            return Ok(UsageChargeResult {
                status: USAGE_INSUFFICIENT,
                balance: Some(balance),
            });
        }
        let new_balance = balance - charge;
        wallet_ledger::set_balance(
            db,
            &mut tx,
            account.telegram_id,
            balance,
            new_balance,
            &billing_change(),
        )
        .await?;
        let mut state = load_json_object(account.billing_state.as_deref());
        let total = json_int(state.get("total_billed")) + charge;
        state.insert("total_billed".into(), Value::from(total));
        state.insert("last_used_traffic".into(), Value::from(used_traffic));
        state.insert("usage_billed_at".into(), Value::from(charged_at));
        db::update::<ResellerAccount>(
            db,
            &mut tx,
            vec![
                ("billing_state", json_dumps_unicode(&Value::Object(state)).into()),
                ("billed_traffic", used_traffic.into()),
            ],
            "WHERE code = ?",
            vec![account_code.into()],
        )
        .await?;
        db::insert::<ResellerBillingSnapshot>(
            db,
            &mut tx,
            vec![
                ("account_code", account_code.into()),
                ("used_traffic", used_traffic.into()),
                ("billed_amount", charge.into()),
                ("snapshot_at", charged_at.into()),
                ("used_bytes", used_bytes.into()),
                ("unit_price", unit_price.into()),
                ("period_start", period_start.into()),
                ("is_debt", is_debt.then_some(true).into()),
            ],
        )
        .await?;
        tx.commit().await?;
        Ok(UsageChargeResult {
            status: if is_debt { USAGE_DEBT } else { USAGE_CHARGED },
            balance: Some(new_balance),
        })
    }
    .await;
    match result {
        Ok(outcome) => outcome,
        Err(err) => {
            tracing::error!("Failed to record usage charge account={account_code}: {err}");
            UsageChargeResult::stale()
        }
    }
}

/// Takes the hourly charge from the wallet and moves the billing state in one transaction, so a
/// failure in between can neither charge the same minutes twice nor skip them.
/// `state` is the billing state the charge was computed from; a newer one makes it stale.
#[allow(clippy::too_many_arguments)]
pub async fn record_hourly_charge(
    db: &Db,
    account_code: i64,
    state: &Map<String, Value>,
    next_billed_at: i64,
    carry: f64,
    amount: i64,
    minutes: i64,
    charged_at: i64,
    hourly_rate: f64,
) -> DbResult<UsageChargeResult> {
    let bucket = charged_at - charged_at.rem_euclid(3600);
    let mut tx = db.pool().begin().await?;
    let tail = format!("WHERE code = ?{}", for_update(db.dialect()));
    let Some(account) = fetch_model::<ResellerAccount>(db, &mut tx, &tail, vec![account_code.into()]).await?
    else {
        return Ok(UsageChargeResult::stale());
    };
    let mut current = load_json_object(account.billing_state.as_deref());
    if current.get("last_billed_at") != state.get("last_billed_at") {
        return Ok(UsageChargeResult::stale());
    }
    let balance = wallet_ledger::lock_balance(db, &mut tx, account.telegram_id).await?;
    let Some(balance) = balance.filter(|balance| *balance >= amount) else {
        return Ok(UsageChargeResult {
            status: USAGE_INSUFFICIENT,
            balance,
        });
    };
    wallet_ledger::set_balance(
        db,
        &mut tx,
        account.telegram_id,
        balance,
        balance - amount,
        &billing_change(),
    )
    .await?;
    let total = json_int(current.get("total_billed")) + amount;
    current.insert("last_billed_at".into(), Value::from(next_billed_at));
    current.insert("hourly_carry".into(), Value::from(carry));
    current.insert("total_billed".into(), Value::from(total));
    db::update::<ResellerAccount>(
        db,
        &mut tx,
        vec![(
            "billing_state",
            json_dumps_unicode(&Value::Object(current)).into(),
        )],
        "WHERE code = ?",
        vec![account_code.into()],
    )
    .await?;
    let row = fetch_model::<ResellerBillingSnapshot>(
        db,
        &mut tx,
        "WHERE account_code = ? AND snapshot_at = ? AND billed_minutes IS NOT NULL",
        vec![account_code.into(), bucket.into()],
    )
    .await?;
    match row {
        None => {
            db::insert::<ResellerBillingSnapshot>(
                db,
                &mut tx,
                vec![
                    ("account_code", account_code.into()),
                    ("used_traffic", 0i64.into()),
                    ("billed_amount", amount.into()),
                    ("billed_minutes", minutes.into()),
                    ("snapshot_at", bucket.into()),
                    ("unit_price", hourly_rate.into()),
                ],
            )
            .await?;
        }
        Some(row) => {
            let set = vec![
                ("billed_amount", SqlValue::from(row.billed_amount + amount)),
                (
                    "billed_minutes",
                    SqlValue::from(row.billed_minutes.unwrap_or(0) + minutes),
                ),
                ("unit_price", hourly_rate.into()),
            ];
            db::update::<ResellerBillingSnapshot>(db, &mut tx, set, "WHERE id = ?", vec![row.id.into()])
                .await?;
        }
    }
    tx.commit().await?;
    Ok(UsageChargeResult {
        status: USAGE_CHARGED,
        balance: Some(balance - amount),
    })
}

pub async fn get_previous_usage_snapshots(
    db: &Db,
    rows: &[ResellerBillingSnapshot],
) -> HashMap<i64, ResellerBillingSnapshot> {
    let mut previous = HashMap::new();
    let targets: Vec<_> = rows.iter().filter(|row| row.billed_minutes.is_none()).collect();
    if targets.is_empty() {
        return previous;
    }
    let result: DbResult<()> = async {
        let mut conn = db.pool().acquire().await?;
        for row in targets {
            let found = fetch_model::<ResellerBillingSnapshot>(
                db,
                &mut conn,
                "WHERE account_code = ? AND billed_minutes IS NULL \
                 AND (snapshot_at < ? OR (snapshot_at = ? AND id < ?)) \
                 ORDER BY snapshot_at DESC, id DESC LIMIT ?",
                vec![
                    row.account_code.into(),
                    row.snapshot_at.into(),
                    row.snapshot_at.into(),
                    row.id.into(),
                    1i64.into(),
                ],
            )
            .await?;
            if let Some(found) = found {
                previous.insert(row.id, found);
            }
        }
        Ok(())
    }
    .await;
    if let Err(err) = result {
        tracing::error!("Failed to load previous billing snapshots: {err}");
    }
    previous
}

pub async fn sum_billed_since(db: &Db, account_codes: &[i64], since: i64) -> HashMap<i64, i64> {
    if account_codes.is_empty() {
        return HashMap::new();
    }
    let sql = format!(
        "SELECT account_code, {} FROM reseller_billing_snapshots \
         WHERE account_code IN ({}) AND snapshot_at >= ? GROUP BY account_code",
        int_aggregate(db.dialect(), "SUM(billed_amount)"),
        placeholders(account_codes.len())
    );
    let mut binds: Vec<SqlValue> = account_codes.iter().map(|c| SqlValue::from(*c)).collect();
    binds.push(since.into());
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
            .collect::<DbResult<HashMap<_, _>>>()
    };
    match result.await {
        Ok(totals) => totals,
        Err(err) => {
            tracing::error!("Failed to sum billed amounts: {err}");
            HashMap::new()
        }
    }
}

pub async fn delete_snapshots_before(db: &Db, cutoff_ts: i64) -> u64 {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let removed = db::delete::<ResellerBillingSnapshot>(
            db,
            &mut tx,
            "WHERE snapshot_at < ?",
            vec![cutoff_ts.into()],
        )
        .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(removed)
    };
    match result.await {
        Ok(removed) => removed,
        Err(err) => {
            tracing::error!("Failed to purge old billing snapshots: {err}");
            0
        }
    }
}
