use pgb_core::Db;

use crate::db::{self, DbResult, SqlValue, fetch_model, fetch_models, for_update};
use crate::models::AutoCard;
use crate::repo::cryptopayments::shared::{column_values, fetch_one_or_none};
use crate::repo::transactions::{self, calculate_payment_bonus};
use crate::repo::wallet_ledger::{self, Change, Reason};

pub const CODE_MIN: i64 = 55555;
pub const CODE_MAX: i64 = 999_999;

#[derive(Debug, Clone)]
pub struct AutoCardCredit {
    pub invoice: AutoCard,
    pub bonus: i64,
    pub new_balance: i64,
}

#[allow(clippy::too_many_arguments)]
pub async fn create(
    db: &Db,
    code: i64,
    time: i64,
    amount: i64,
    first_amount: i64,
    id: i64,
    status: bool,
    msg_id: Option<i64>,
) -> Option<AutoCard> {
    let result = async {
        let mut tx = db.pool().begin().await?;
        db::insert::<AutoCard>(
            db,
            &mut tx,
            vec![
                ("code", code.into()),
                ("time", time.into()),
                ("amount", amount.into()),
                ("first_amount", first_amount.into()),
                ("id", id.into()),
                ("status", status.into()),
                ("msg_id", msg_id.into()),
            ],
        )
        .await?;
        tx.commit().await
    };
    match result.await {
        Ok(()) => Some(AutoCard {
            code,
            time,
            amount,
            first_amount,
            id,
            status: Some(status),
            msg_id,
        }),
        Err(err) => {
            tracing::error!("Error creating AutoCard: {err}");
            None
        }
    }
}

pub async fn read(db: &Db, code: i64) -> DbResult<Option<AutoCard>> {
    let mut conn = db.pool().acquire().await?;
    fetch_one_or_none::<AutoCard>(db, &mut conn, "WHERE code = ?", vec![code.into()]).await
}

pub async fn update(db: &Db, code: i64, fields: Vec<(&str, SqlValue)>) -> DbResult<Option<AutoCard>> {
    let mut tx = db.pool().begin().await?;
    if fetch_one_or_none::<AutoCard>(db, &mut tx, "WHERE code = ?", vec![code.into()])
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let set = column_values::<AutoCard>(fields);
    let new_code = set.iter().find_map(|(key, value)| match (key, value) {
        (&"code", SqlValue::Int(Some(v))) => Some(*v),
        _ => None,
    });
    db::update::<AutoCard>(db, &mut tx, set, "WHERE code = ?", vec![code.into()]).await?;
    let key = new_code.unwrap_or(code);
    let row = fetch_model::<AutoCard>(db, &mut tx, "WHERE code = ?", vec![key.into()]).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn delete(db: &Db, code: i64) -> DbResult<bool> {
    let mut tx = db.pool().begin().await?;
    if fetch_one_or_none::<AutoCard>(db, &mut tx, "WHERE code = ?", vec![code.into()])
        .await?
        .is_none()
    {
        return Ok(false);
    }
    db::delete::<AutoCard>(db, &mut tx, "WHERE code = ?", vec![code.into()]).await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn get_expired_pending(db: &Db, cutoff_ts: i64) -> DbResult<Vec<AutoCard>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<AutoCard>(
        db,
        &mut conn,
        "WHERE status = ? AND time <= ?",
        vec![false.into(), cutoff_ts.into()],
    )
    .await
}

pub async fn count_pending(db: &Db) -> DbResult<i64> {
    let mut conn = db.pool().acquire().await?;
    Ok(db::fetch_int(
        db,
        &mut conn,
        "SELECT COUNT(*) FROM auto_cart WHERE status = ?",
        vec![false.into()],
    )
    .await?
    .unwrap_or(0))
}

pub async fn get_all(db: &Db) -> DbResult<Vec<AutoCard>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<AutoCard>(db, &mut conn, "", vec![]).await
}

pub async fn exists_by_amount(db: &Db, amount: i64) -> DbResult<bool> {
    let mut conn = db.pool().acquire().await?;
    Ok(
        fetch_one_or_none::<AutoCard>(db, &mut conn, "WHERE amount = ?", vec![amount.into()])
            .await?
            .is_some(),
    )
}

pub async fn delete_by_amount(db: &Db, amount: i64) -> DbResult<bool> {
    let mut tx = db.pool().begin().await?;
    let Some(card) =
        fetch_one_or_none::<AutoCard>(db, &mut tx, "WHERE amount = ?", vec![amount.into()]).await?
    else {
        return Ok(false);
    };
    db::delete::<AutoCard>(db, &mut tx, "WHERE code = ?", vec![card.code.into()]).await?;
    tx.commit().await?;
    Ok(true)
}

/// Settles the pending invoice of an amount together with its wallet credit, so that a failure
/// leaves the invoice pending for the next delivery of the message.
pub async fn approve_and_credit(
    db: &Db,
    amount: i64,
    bonus_enabled: bool,
    bonus_percent: i64,
) -> DbResult<Option<AutoCardCredit>> {
    let mut tx = db.pool().begin().await?;
    let tail = format!("WHERE amount = ? AND status = ?{}", for_update(db.dialect()));
    let Some(card) =
        fetch_one_or_none::<AutoCard>(db, &mut tx, &tail, vec![amount.into(), false.into()]).await?
    else {
        return Ok(None);
    };
    let bonus = calculate_payment_bonus(card.first_amount, bonus_enabled, bonus_percent);
    let change = Change::new(Reason::TopupCard).about("sms_payment", card.code);
    let new_balance = wallet_ledger::shift(db, &mut tx, card.id, card.first_amount + bonus, &change)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    transactions::insert(
        db,
        &mut tx,
        card.id,
        card.first_amount,
        "auto",
        "approved",
        (None, None),
    )
    .await?;
    db::update::<AutoCard>(
        db,
        &mut tx,
        vec![("status", true.into())],
        "WHERE code = ?",
        vec![card.code.into()],
    )
    .await?;
    tx.commit().await?;
    Ok(Some(AutoCardCredit {
        invoice: AutoCard {
            status: Some(true),
            ..card
        },
        bonus,
        new_balance,
    }))
}
