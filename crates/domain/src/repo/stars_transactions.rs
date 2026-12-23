use pgb_core::Db;
use pgb_core::time::now_secs;
use rand::Rng;

use crate::db::{self, DbResult, SqlValue, fetch_model, fetch_models, for_update, get_opt_i64_at};
use crate::models::StarsTransaction;
use crate::repo::cryptopayments::shared::{column_values, fetch_one_or_none, is_integrity_error};
use crate::repo::wallet_ledger::{self, Change, Reason};

pub const STARS_INVOICE_TTL_SECONDS: i64 = 1800;

const INVOICE_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

fn new_invoice_no() -> String {
    let mut rng = rand::rng();
    (0..8)
        .map(|_| INVOICE_ALPHABET[rng.random_range(0..INVOICE_ALPHABET.len())] as char)
        .collect()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct CountTotal {
    pub count: i64,
    pub total_amount: i64,
}

pub(crate) async fn count_total(db: &Db, sql: &str, binds: Vec<SqlValue>) -> DbResult<CountTotal> {
    let row = db::bind_all(sqlx::query(&db.sql(sql)), binds)
        .fetch_one(db.pool())
        .await?;
    Ok(CountTotal {
        count: get_opt_i64_at(&row, 0)?.unwrap_or(0),
        total_amount: get_opt_i64_at(&row, 1)?.unwrap_or(0),
    })
}

pub async fn create(
    db: &Db,
    user_id: i64,
    amount: i64,
    stars: i64,
    status: &str,
) -> anyhow::Result<StarsTransaction> {
    let mut last_error = None;
    for _ in 0..5 {
        let invoice_no = new_invoice_no();
        let created_at = now_secs();
        let attempt = async {
            let mut tx = db.pool().begin().await?;
            let id = db::insert::<StarsTransaction>(
                db,
                &mut tx,
                vec![
                    ("user_id", user_id.into()),
                    ("amount", amount.into()),
                    ("stars", stars.into()),
                    ("status", status.into()),
                    ("invoice_no", invoice_no.as_str().into()),
                    ("created_at", created_at.into()),
                ],
            )
            .await?;
            tx.commit().await?;
            DbResult::Ok(id)
        };
        match attempt.await {
            Ok(id) => {
                return Ok(StarsTransaction {
                    id: id.unwrap_or_default(),
                    invoice_no,
                    user_id,
                    amount,
                    stars,
                    status: status.to_string(),
                    created_at,
                    paid_at: None,
                    message_id: None,
                });
            }
            Err(err) if is_integrity_error(&err) => last_error = Some(err),
            Err(err) => return Err(err.into()),
        }
    }
    anyhow::bail!(
        "Could not generate unique invoice number: {}",
        last_error.map_or_else(|| "None".to_string(), |err| err.to_string())
    )
}

pub async fn get(db: &Db, tx_id: i64) -> DbResult<Option<StarsTransaction>> {
    let mut conn = db.pool().acquire().await?;
    fetch_one_or_none::<StarsTransaction>(db, &mut conn, "WHERE id = ?", vec![tx_id.into()]).await
}

pub async fn update(
    db: &Db,
    tx_id: i64,
    fields: Vec<(&str, SqlValue)>,
) -> DbResult<Option<StarsTransaction>> {
    let mut tx = db.pool().begin().await?;
    if fetch_one_or_none::<StarsTransaction>(db, &mut tx, "WHERE id = ?", vec![tx_id.into()])
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let set = column_values::<StarsTransaction>(fields);
    db::update::<StarsTransaction>(db, &mut tx, set, "WHERE id = ?", vec![tx_id.into()]).await?;
    let row = fetch_model::<StarsTransaction>(db, &mut tx, "WHERE id = ?", vec![tx_id.into()]).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn approve_and_credit(
    db: &Db,
    tx_id: i64,
    total_amount: i64,
    paid_at: i64,
) -> DbResult<Option<(StarsTransaction, i64)>> {
    let mut tx = db.pool().begin().await?;
    let tail = format!("WHERE id = ?{}", for_update(db.dialect()));
    let invoice = fetch_one_or_none::<StarsTransaction>(db, &mut tx, &tail, vec![tx_id.into()]).await?;
    let Some(invoice) = invoice.filter(|row| matches!(row.status.as_str(), "pending" | "expired")) else {
        tx.commit().await?;
        return Ok(None);
    };
    let Some(balance) = wallet_ledger::lock_balance(db, &mut tx, invoice.user_id).await? else {
        tx.commit().await?;
        return Ok(None);
    };
    let new_balance = balance + total_amount;
    wallet_ledger::set_balance(
        db,
        &mut tx,
        invoice.user_id,
        balance,
        new_balance,
        &Change::new(Reason::TopupStars).about("stars", tx_id),
    )
    .await?;
    db::update::<StarsTransaction>(
        db,
        &mut tx,
        vec![("status", "approved".into()), ("paid_at", paid_at.into())],
        "WHERE id = ?",
        vec![tx_id.into()],
    )
    .await?;
    tx.commit().await?;
    Ok(Some((
        StarsTransaction {
            status: "approved".into(),
            paid_at: Some(paid_at),
            ..invoice
        },
        new_balance,
    )))
}

pub async fn get_user_stats(db: &Db, user_id: i64) -> DbResult<CountTotal> {
    let sql = format!(
        "SELECT COUNT(*), {} FROM stars_transactions WHERE user_id = ? AND status = ?",
        db::int_aggregate(db.dialect(), "SUM(amount)")
    );
    count_total(db, &sql, vec![user_id.into(), "approved".into()]).await
}

pub async fn get_user_all_transactions(
    db: &Db,
    user_id: i64,
    limit: Option<i64>,
) -> DbResult<Vec<StarsTransaction>> {
    let mut conn = db.pool().acquire().await?;
    let mut tail = "WHERE user_id = ? ORDER BY created_at DESC".to_string();
    let mut binds: Vec<SqlValue> = vec![user_id.into()];
    if let Some(limit) = limit {
        tail.push_str(" LIMIT ?");
        binds.push(limit.into());
    }
    fetch_models::<StarsTransaction>(db, &mut conn, &tail, binds).await
}

pub async fn count_user_transactions(db: &Db, user_id: i64) -> DbResult<i64> {
    let mut conn = db.pool().acquire().await?;
    Ok(db::fetch_int(
        db,
        &mut conn,
        "SELECT COUNT(*) FROM stars_transactions WHERE user_id = ?",
        vec![user_id.into()],
    )
    .await?
    .unwrap_or(0))
}

pub async fn get_user_transaction_by_id(
    db: &Db,
    user_id: i64,
    tx_id: i64,
) -> DbResult<Option<StarsTransaction>> {
    let mut conn = db.pool().acquire().await?;
    fetch_one_or_none::<StarsTransaction>(
        db,
        &mut conn,
        "WHERE user_id = ? AND id = ?",
        vec![user_id.into(), tx_id.into()],
    )
    .await
}

pub async fn get_period_stats(db: &Db, start_ts: i64, end_ts: Option<i64>) -> DbResult<CountTotal> {
    let mut sql = format!(
        "SELECT COUNT(*), {} FROM stars_transactions WHERE status = ? AND COALESCE(paid_at, created_at) >= ?",
        db::int_aggregate(db.dialect(), "SUM(amount)")
    );
    let mut binds: Vec<SqlValue> = vec!["approved".into(), start_ts.into()];
    if let Some(end) = end_ts {
        sql.push_str(" AND COALESCE(paid_at, created_at) < ?");
        binds.push(end.into());
    }
    count_total(db, &sql, binds).await
}

pub async fn expire_pending_before(db: &Db, expire_before: i64) -> DbResult<Vec<StarsTransaction>> {
    let mut tx = db.pool().begin().await?;
    let pending = fetch_models::<StarsTransaction>(
        db,
        &mut tx,
        "WHERE status = ? AND created_at <= ?",
        vec!["pending".into(), expire_before.into()],
    )
    .await?;
    if pending.is_empty() {
        tx.commit().await?;
        return Ok(pending);
    }
    let mut expired = Vec::with_capacity(pending.len());
    for row in pending {
        // A payment approved since the read above must stay approved.
        let changed = db::update::<StarsTransaction>(
            db,
            &mut tx,
            vec![("status", "expired".into())],
            "WHERE id = ? AND status = ?",
            vec![row.id.into(), "pending".into()],
        )
        .await?;
        if changed == 1 {
            expired.push(row);
        }
    }
    tx.commit().await?;
    Ok(expired)
}
