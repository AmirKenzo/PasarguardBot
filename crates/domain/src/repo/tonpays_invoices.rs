use pgb_core::Db;
use pgb_core::time::now_secs;
use rand::Rng;

use crate::db::{self, DbResult, SqlValue, fetch_model, fetch_models, for_update, placeholders};
use crate::models::TonPaysInvoice;
use crate::repo::cryptopayments::shared::{column_values, fetch_one_or_none, is_integrity_error};
use crate::repo::wallet_ledger::{self, Change, Reason};

pub const OPEN_STATUSES: [&str; 3] = ["pending", "processing", "need_action"];
const ID_MIN: i64 = 10_000_000_000;
const ID_MAX: i64 = 99_999_999_999;

fn open_binds() -> Vec<SqlValue> {
    OPEN_STATUSES.iter().map(|s| SqlValue::from(*s)).collect()
}

pub async fn create(
    db: &Db,
    user_id: i64,
    amount: i64,
    mode: &str,
    source: &str,
) -> anyhow::Result<TonPaysInvoice> {
    let mut last_error = None;
    for _ in 0..5 {
        let local_id = rand::rng().random_range(ID_MIN..=ID_MAX);
        let now = now_secs();
        let order_id = format!("KZ{local_id}");
        let attempt = async {
            let mut tx = db.pool().begin().await?;
            db::insert::<TonPaysInvoice>(
                db,
                &mut tx,
                vec![
                    ("id", local_id.into()),
                    ("order_id", order_id.as_str().into()),
                    ("user_id", user_id.into()),
                    ("amount", amount.into()),
                    ("mode", mode.into()),
                    ("source", source.into()),
                    ("status", "pending".into()),
                    ("receipt_sent", false.into()),
                    ("created_at", now.into()),
                    ("updated_at", now.into()),
                ],
            )
            .await?;
            tx.commit().await
        };
        match attempt.await {
            Ok(()) => {
                return Ok(TonPaysInvoice {
                    id: local_id,
                    order_id,
                    invoice_id: None,
                    user_id,
                    mode: mode.to_string(),
                    source: source.to_string(),
                    amount,
                    final_amount: None,
                    credited_amount: None,
                    status: "pending".into(),
                    invoice_url: None,
                    web_invoice_url: None,
                    card_number: None,
                    card_name: None,
                    receipt_sent: false,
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
        "Could not allocate a unique TonPays order id: {}",
        last_error.map_or_else(|| "None".to_string(), |err| err.to_string())
    )
}

pub async fn get(db: &Db, local_id: i64) -> DbResult<Option<TonPaysInvoice>> {
    let mut conn = db.pool().acquire().await?;
    fetch_one_or_none::<TonPaysInvoice>(db, &mut conn, "WHERE id = ?", vec![local_id.into()]).await
}

pub async fn get_by_invoice_id(db: &Db, invoice_id: &str) -> DbResult<Option<TonPaysInvoice>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<TonPaysInvoice>(db, &mut conn, "WHERE invoice_id = ?", vec![invoice_id.into()]).await
}

pub async fn get_for_user(db: &Db, local_id: i64, user_id: i64) -> DbResult<Option<TonPaysInvoice>> {
    let mut conn = db.pool().acquire().await?;
    fetch_one_or_none::<TonPaysInvoice>(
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
) -> DbResult<Option<TonPaysInvoice>> {
    let mut tx = db.pool().begin().await?;
    if fetch_one_or_none::<TonPaysInvoice>(db, &mut tx, "WHERE id = ?", vec![local_id.into()])
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let mut set: Vec<(&str, SqlValue)> = column_values::<TonPaysInvoice>(fields)
        .into_iter()
        .filter(|(key, _)| *key != "updated_at")
        .collect();
    set.push(("updated_at", now_secs().into()));
    db::update::<TonPaysInvoice>(db, &mut tx, set, "WHERE id = ?", vec![local_id.into()]).await?;
    let row = fetch_model::<TonPaysInvoice>(db, &mut tx, "WHERE id = ?", vec![local_id.into()]).await?;
    tx.commit().await?;
    Ok(row)
}

// A single conditional UPDATE, so a stale snapshot can never reopen a final invoice.
pub async fn update_if_open(
    db: &Db,
    local_id: i64,
    fields: Vec<(&str, SqlValue)>,
) -> DbResult<Option<TonPaysInvoice>> {
    let mut set: Vec<(&str, SqlValue)> = column_values::<TonPaysInvoice>(fields)
        .into_iter()
        .filter(|(key, _)| *key != "updated_at")
        .collect();
    set.push(("updated_at", now_secs().into()));
    let tail = format!(
        "WHERE id = ? AND status IN ({})",
        placeholders(OPEN_STATUSES.len())
    );
    let mut binds = vec![SqlValue::from(local_id)];
    binds.extend(open_binds());
    let mut tx = db.pool().begin().await?;
    let updated = db::update::<TonPaysInvoice>(db, &mut tx, set, &tail, binds).await?;
    tx.commit().await?;
    if updated == 0 {
        return Ok(None);
    }
    get(db, local_id).await
}

pub async fn delete(db: &Db, local_id: i64) -> DbResult<()> {
    let mut tx = db.pool().begin().await?;
    if fetch_one_or_none::<TonPaysInvoice>(db, &mut tx, "WHERE id = ?", vec![local_id.into()])
        .await?
        .is_some()
    {
        db::delete::<TonPaysInvoice>(db, &mut tx, "WHERE id = ?", vec![local_id.into()]).await?;
        tx.commit().await?;
    }
    Ok(())
}

pub async fn count_open_for_user(db: &Db, user_id: i64) -> DbResult<i64> {
    let mut conn = db.pool().acquire().await?;
    let sql = format!(
        "SELECT COUNT(*) FROM tonpays_invoices WHERE user_id = ? AND status IN ({})",
        placeholders(OPEN_STATUSES.len())
    );
    let mut binds = vec![SqlValue::from(user_id)];
    binds.extend(open_binds());
    Ok(db::fetch_int(db, &mut conn, &sql, binds).await?.unwrap_or(0))
}

pub async fn list_open(db: &Db, limit: i64) -> DbResult<Vec<TonPaysInvoice>> {
    let mut conn = db.pool().acquire().await?;
    let tail = format!(
        "WHERE status IN ({}) AND invoice_id IS NOT NULL ORDER BY updated_at ASC LIMIT ?",
        placeholders(OPEN_STATUSES.len())
    );
    let mut binds = open_binds();
    binds.push(limit.into());
    fetch_models::<TonPaysInvoice>(db, &mut conn, &tail, binds).await
}

pub async fn list_for_user(db: &Db, user_id: i64, limit: Option<i64>) -> DbResult<Vec<TonPaysInvoice>> {
    let mut conn = db.pool().acquire().await?;
    let mut tail = "WHERE user_id = ? AND invoice_id IS NOT NULL ORDER BY created_at DESC".to_string();
    let mut binds: Vec<SqlValue> = vec![user_id.into()];
    if let Some(limit) = limit {
        tail.push_str(" LIMIT ?");
        binds.push(limit.into());
    }
    fetch_models::<TonPaysInvoice>(db, &mut conn, &tail, binds).await
}

pub async fn count_for_user(db: &Db, user_id: i64) -> DbResult<i64> {
    let mut conn = db.pool().acquire().await?;
    Ok(db::fetch_int(
        db,
        &mut conn,
        "SELECT COUNT(*) FROM tonpays_invoices WHERE user_id = ? AND invoice_id IS NOT NULL",
        vec![user_id.into()],
    )
    .await?
    .unwrap_or(0))
}

pub async fn approve_and_credit(db: &Db, local_id: i64, total_amount: i64) -> Option<(TonPaysInvoice, i64)> {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let tail = format!("WHERE id = ?{}", for_update(db.dialect()));
        let invoice = fetch_one_or_none::<TonPaysInvoice>(db, &mut tx, &tail, vec![local_id.into()]).await?;
        let Some(invoice) = invoice.filter(|row| OPEN_STATUSES.contains(&row.status.as_str())) else {
            tx.commit().await?;
            return DbResult::Ok(None);
        };
        let Some(balance) = wallet_ledger::lock_balance(db, &mut tx, invoice.user_id).await? else {
            tx.commit().await?;
            return Ok(None);
        };
        let now = now_secs();
        let new_balance = balance + total_amount;
        wallet_ledger::set_balance(
            db,
            &mut tx,
            invoice.user_id,
            balance,
            new_balance,
            &Change::new(Reason::TopupTonpays).about("tonpays", local_id),
        )
        .await?;
        db::update::<TonPaysInvoice>(
            db,
            &mut tx,
            vec![
                ("status", "completed".into()),
                ("credited_amount", total_amount.into()),
                ("paid_at", now.into()),
                ("updated_at", now.into()),
            ],
            "WHERE id = ?",
            vec![local_id.into()],
        )
        .await?;
        tx.commit().await?;
        Ok(Some((
            TonPaysInvoice {
                status: "completed".into(),
                credited_amount: Some(total_amount),
                paid_at: Some(now),
                updated_at: Some(now),
                ..invoice
            },
            new_balance,
        )))
    };
    match result.await {
        Ok(outcome) => outcome,
        Err(err) => {
            tracing::error!("TonPays approve_and_credit failed for {local_id}: {err}");
            None
        }
    }
}
