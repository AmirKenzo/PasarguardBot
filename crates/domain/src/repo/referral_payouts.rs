use pgb_core::Db;
use pgb_core::i18n::tr;
use pgb_core::i18n::{fa, fa_with};
use pgb_core::time::now_secs;

use crate::db::{
    self, DbResult, SqlValue, fetch_model, fetch_models, for_update, get_opt_i64, get_opt_i64_at,
    get_opt_string_at, int_aggregate, placeholders,
};
use crate::models::{ReferralPayout, ReferralReward};
use crate::repo::wallet_ledger::{self, Change, Reason};

pub const REWARD_AVAILABLE: &str = "available";
pub const REWARD_REQUESTED: &str = "requested";
pub const REWARD_PAID: &str = "paid";
pub const REWARD_CONVERTED: &str = "converted";

pub const PAYOUT_CARD: &str = "card";
pub const PAYOUT_WALLET: &str = "wallet";
pub const PAYOUT_PENDING: &str = "pending";
pub const PAYOUT_PAID: &str = "paid";
pub const PAYOUT_REJECTED: &str = "rejected";
pub const PAYOUT_COMPLETED: &str = "completed";

fn msg_min_amount(min_amount: i64) -> String {
    fa_with(
        "errors.cash_out_below_minimum",
        &[("amount", &thousands(min_amount))],
    )
}

fn thousands(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if value < 0 {
        out.insert(0, '-');
    }
    out
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct EarningsSummary {
    pub available: i64,
    pub requested: i64,
    pub paid: i64,
    pub converted: i64,
}

pub async fn earnings_summary(db: &Db, user_id: i64) -> EarningsSummary {
    let statuses = [REWARD_AVAILABLE, REWARD_REQUESTED, REWARD_PAID, REWARD_CONVERTED];
    let sql = format!(
        "SELECT status, {} FROM referral_rewards WHERE referrer_id = ? AND status IN ({}) GROUP BY status",
        int_aggregate(db.dialect(), "COALESCE(SUM(reward_amount), 0)"),
        placeholders(statuses.len())
    );
    let mut binds = vec![SqlValue::from(user_id)];
    binds.extend(statuses.iter().map(|s| SqlValue::from(*s)));
    let result = async {
        let rows = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
            .fetch_all(db.pool())
            .await?;
        rows.iter()
            .map(|row| {
                Ok((
                    get_opt_string_at(row, 0)?.unwrap_or_default(),
                    get_opt_i64_at(row, 1)?.unwrap_or(0),
                ))
            })
            .collect::<DbResult<Vec<_>>>()
    };
    let rows = match result.await {
        Ok(rows) => rows,
        Err(err) => {
            tracing::error!("Error reading referral earnings for {user_id}: {err}");
            return EarningsSummary::default();
        }
    };
    let total = |status: &str| {
        rows.iter()
            .rev()
            .find(|(s, _)| s == status)
            .map_or(0, |(_, t)| *t)
    };
    EarningsSummary {
        available: total(REWARD_AVAILABLE),
        requested: total(REWARD_REQUESTED),
        paid: total(REWARD_PAID),
        converted: total(REWARD_CONVERTED),
    }
}

pub async fn get_payout(db: &Db, payout_id: i64) -> Option<ReferralPayout> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<ReferralPayout>(db, &mut conn, "WHERE id = ?", vec![payout_id.into()]).await
    };
    match result.await {
        Ok(row) => row,
        Err(err) => {
            tracing::error!("Error reading referral payout {payout_id}: {err}");
            None
        }
    }
}

pub async fn pending_payout(db: &Db, user_id: i64) -> Option<ReferralPayout> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<ReferralPayout>(
            db,
            &mut conn,
            "WHERE user_id = ? AND status = ? LIMIT ?",
            vec![user_id.into(), PAYOUT_PENDING.into(), 1i64.into()],
        )
        .await
    };
    match result.await {
        Ok(row) => row,
        Err(err) => {
            tracing::error!("Error reading pending referral payout for {user_id}: {err}");
            None
        }
    }
}

pub async fn list_payouts(
    db: &Db,
    status: Option<&str>,
    page: i64,
    per_page: i64,
) -> (Vec<ReferralPayout>, i64) {
    let page = page.max(1);
    let per_page = per_page.clamp(1, 100);
    let status = status.filter(|s| !s.is_empty());
    let (where_sql, binds): (&str, Vec<SqlValue>) = match status {
        Some(status) => ("WHERE status = ?", vec![status.into()]),
        None => ("", vec![]),
    };
    let result = async {
        let mut conn = db.pool().acquire().await?;
        let total = db::fetch_int(
            db,
            &mut conn,
            &format!("SELECT COUNT(*) FROM referral_payouts {where_sql}"),
            binds.clone(),
        )
        .await?
        .unwrap_or(0);
        let mut page_binds = binds;
        page_binds.push(per_page.into());
        page_binds.push(((page - 1) * per_page).into());
        let rows = fetch_models::<ReferralPayout>(
            db,
            &mut conn,
            format!("{where_sql} ORDER BY id DESC LIMIT ? OFFSET ?").trim_start(),
            page_binds,
        )
        .await?;
        Ok::<_, sqlx::Error>((rows, total))
    };
    match result.await {
        Ok(page) => page,
        Err(err) => {
            tracing::error!("Error listing referral payouts: {err}");
            (Vec::new(), 0)
        }
    }
}

pub async fn cash_out(
    db: &Db,
    user_id: i64,
    method: &str,
    min_amount: i64,
    card_number: Option<&str>,
    card_holder: Option<&str>,
) -> (Option<ReferralPayout>, String) {
    if method != PAYOUT_CARD && method != PAYOUT_WALLET {
        return (None, fa("errors.cash_out_bad_method").into());
    }
    let lock = for_update(db.dialect());
    let result: DbResult<Result<ReferralPayout, String>> = async {
        let mut tx = db.pool().begin().await?;
        if method == PAYOUT_CARD {
            let open = sqlx::query(&db.sql(&format!(
                "SELECT id FROM referral_payouts WHERE user_id = ? AND status = ? LIMIT ?{lock}"
            )))
            .bind(user_id)
            .bind(PAYOUT_PENDING)
            .bind(1i64)
            .fetch_optional(&mut *tx)
            .await?;
            if open.is_some() {
                return Ok(Err(fa("errors.cash_out_pending").to_string()));
            }
        }
        let rewards = sqlx::query(&db.sql(&format!(
            "SELECT id, reward_amount FROM referral_rewards WHERE referrer_id = ? AND status = ?{lock}"
        )))
        .bind(user_id)
        .bind(REWARD_AVAILABLE)
        .fetch_all(&mut *tx)
        .await?;
        let mut ids = Vec::with_capacity(rewards.len());
        let mut total = 0i64;
        for row in &rewards {
            ids.push(db::get_i64(row, "id")?);
            total += get_opt_i64(row, "reward_amount")?.unwrap_or(0);
        }
        if total <= 0 {
            return Ok(Err(fa("errors.cash_out_nothing").to_string()));
        }
        if method == PAYOUT_CARD && total < min_amount {
            return Ok(Err(msg_min_amount(min_amount)));
        }
        let now = now_secs();
        let is_card = method == PAYOUT_CARD;
        let payout_id = db::insert::<ReferralPayout>(
            db,
            &mut tx,
            vec![
                ("user_id", user_id.into()),
                ("amount", total.into()),
                ("method", method.into()),
                (
                    "status",
                    if is_card { PAYOUT_PENDING } else { PAYOUT_COMPLETED }.into(),
                ),
                ("card_number", card_number.into()),
                ("card_holder", card_holder.into()),
                ("created_at", now.into()),
                ("reviewed_at", (!is_card).then_some(now).into()),
            ],
        )
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;

        let mut binds: Vec<SqlValue> = ids.iter().map(|id| SqlValue::from(*id)).collect();
        binds.push(REWARD_AVAILABLE.into());
        let moved = db::update::<ReferralReward>(
            db,
            &mut tx,
            vec![
                (
                    "status",
                    if is_card {
                        REWARD_REQUESTED
                    } else {
                        REWARD_CONVERTED
                    }
                    .into(),
                ),
                ("payout_id", payout_id.into()),
            ],
            &format!("WHERE id IN ({}) AND status = ?", placeholders(ids.len())),
            binds,
        )
        .await?;
        if moved != ids.len() as u64 {
            tx.rollback().await?;
            return Ok(Err(fa("errors.cash_out_concurrent_change").to_string()));
        }
        if method == PAYOUT_WALLET {
            // A missing wallet rolls the payout back, so the earnings stay available.
            let credited = wallet_ledger::shift(
                db,
                &mut tx,
                user_id,
                total,
                &Change::new(Reason::Referral).about("referral_payout", payout_id),
            )
            .await?;
            if credited.is_none() {
                tx.rollback().await?;
                return Ok(Err(tr("errors.cash_out_unknown_user", &[])));
            }
        }
        tx.commit().await?;
        let mut conn = db.pool().acquire().await?;
        let payout = fetch_model::<ReferralPayout>(db, &mut conn, "WHERE id = ?", vec![payout_id.into()])
            .await?
            .ok_or(sqlx::Error::RowNotFound)?;
        Ok(Ok(payout))
    }
    .await;
    match result {
        Ok(Ok(payout)) => (Some(payout), String::new()),
        Ok(Err(reason)) => (None, reason),
        Err(err) => {
            tracing::error!("Error cashing out referral earnings for {user_id}: {err}");
            (None, fa("errors.cash_out_failed").into())
        }
    }
}

pub async fn settle(
    db: &Db,
    payout_id: i64,
    admin_id: i64,
    paid: bool,
    note: Option<&str>,
) -> (Option<ReferralPayout>, String) {
    let lock = for_update(db.dialect());
    let result: DbResult<(Option<ReferralPayout>, String)> = async {
        let mut tx = db.pool().begin().await?;
        let Some(payout) = fetch_model::<ReferralPayout>(
            db,
            &mut tx,
            &format!("WHERE id = ?{lock}"),
            vec![payout_id.into()],
        )
        .await?
        else {
            return Ok((None, fa("errors.payout_not_found").to_string()));
        };
        if payout.status != PAYOUT_PENDING {
            return Ok((Some(payout), fa("errors.payout_already_settled").to_string()));
        }
        let set = if paid {
            vec![("status", SqlValue::from(REWARD_PAID))]
        } else {
            vec![
                ("status", SqlValue::from(REWARD_AVAILABLE)),
                ("payout_id", SqlValue::null_int()),
            ]
        };
        db::update::<ReferralReward>(
            db,
            &mut tx,
            set,
            "WHERE payout_id = ? AND status = ?",
            vec![payout.id.into(), REWARD_REQUESTED.into()],
        )
        .await?;
        db::update::<ReferralPayout>(
            db,
            &mut tx,
            vec![
                ("status", if paid { PAYOUT_PAID } else { PAYOUT_REJECTED }.into()),
                ("admin_id", admin_id.into()),
                ("admin_note", note.into()),
                ("reviewed_at", now_secs().into()),
            ],
            "WHERE id = ?",
            vec![payout.id.into()],
        )
        .await?;
        tx.commit().await?;
        let mut conn = db.pool().acquire().await?;
        let refreshed = fetch_model::<ReferralPayout>(db, &mut conn, "WHERE id = ?", vec![payout_id.into()])
            .await?
            .ok_or(sqlx::Error::RowNotFound)?;
        Ok((Some(refreshed), String::new()))
    }
    .await;
    match result {
        Ok(outcome) => outcome,
        Err(err) => {
            tracing::error!("Error settling referral payout {payout_id}: {err}");
            (None, fa("errors.payout_settle_failed").into())
        }
    }
}
