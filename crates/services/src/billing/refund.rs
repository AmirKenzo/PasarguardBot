use std::time::Duration;

use pgb_core::Db;
use pgb_core::time::now_secs;
use pgb_domain::db::DbResult;
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_domain::repo::{discount_codes, user as user_repo};

use crate::Ctx;

const ATTEMPTS: u64 = 3;

pub async fn give_back(
    ctx: &Ctx,
    user_id: i64,
    amount: i64,
    charge: &Change,
    discount_code: Option<&str>,
) -> Option<i64> {
    let balance = refund(&ctx.app.db, user_id, amount, charge).await;
    if let Some(code) = discount_code {
        discount_codes::release_discount_use(&ctx.app.db, code, user_id).await;
    }
    balance
}

async fn refund(db: &Db, user_id: i64, amount: i64, charge: &Change) -> Option<i64> {
    let started = now_secs();
    let change = charge.refund();
    for attempt in 1..=ATTEMPTS {
        if attempt > 1 {
            tokio::time::sleep(Duration::from_millis(300 * (attempt - 1))).await;
            // A commit whose answer was lost has already paid the money back.
            match refund_balance(db, user_id, amount, &change, started).await {
                Ok(None) => {}
                Ok(balance) => return balance,
                Err(err) => {
                    tracing::warn!("looking up a refund of user={user_id} failed: {err}");
                    continue;
                }
            }
        }
        match user_repo::add_money(db, user_id, amount, &change).await {
            Ok(balance) => return balance,
            Err(err) => tracing::warn!("refund of {amount} to user={user_id} failed: {err}"),
        }
    }
    tracing::error!(
        "{amount} was charged from user={user_id} for {:?} {:?} and could not be refunded, settle it by hand",
        charge.ref_type,
        charge.ref_id
    );
    None
}

async fn refund_balance(
    db: &Db,
    user_id: i64,
    amount: i64,
    change: &Change,
    since: i64,
) -> DbResult<Option<i64>> {
    sqlx::query_scalar(&db.sql(
        "SELECT balance_after FROM wallet_ledger WHERE user_id = ? AND delta = ? AND reason = ? \
         AND COALESCE(ref_id, '') = ? AND created_at >= ? ORDER BY id DESC LIMIT 1",
    ))
    .bind(user_id)
    .bind(amount)
    .bind(Reason::Refund.as_str())
    .bind(change.ref_id.clone().unwrap_or_default())
    .bind(since)
    .fetch_optional(db.pool())
    .await
}
