use pgb_core::Db;
use pgb_core::i18n::fa;
use pgb_core::time::now_secs;

use crate::db::{self, DbResult, Model, SqlValue, fetch_model, get_opt_i64_at, int_aggregate, placeholders};
use crate::models::{ReferralReward, ReferralSettings};
use crate::repo::reseller_accounts::is_integrity_error;
use crate::repo::wallet_ledger::{self, Change, Reason};

pub const PAID_REWARD_STATUSES: [&str; 5] = ["completed", "available", "requested", "paid", "converted"];

fn paid_in() -> String {
    format!("status IN ({})", placeholders(PAID_REWARD_STATUSES.len()))
}

fn paid_binds() -> Vec<SqlValue> {
    PAID_REWARD_STATUSES.iter().map(|s| SqlValue::from(*s)).collect()
}

pub async fn get_settings(db: &Db) -> Option<ReferralSettings> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<ReferralSettings>(db, &mut conn, "", vec![]).await
    };
    match result.await {
        Ok(Some(settings)) => Some(settings),
        Ok(None) => create_default_settings(db).await,
        Err(err) => {
            tracing::error!("Error retrieving referral settings: {err}");
            None
        }
    }
}

pub async fn create_default_settings(db: &Db) -> Option<ReferralSettings> {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let id = db::insert::<ReferralSettings>(
            db,
            &mut tx,
            vec![
                ("referral_enabled", true.into()),
                ("referral_reward_amount", 40000i64.into()),
                ("referral_bonus_amount", 40000i64.into()),
                ("referral_banner_text", fa("referral.default_banner").into()),
                ("referral_reward_mode", "fixed".into()),
                ("referral_reward_percent", 10i64.into()),
                ("referral_reward_max", 0i64.into()),
                ("referral_bonus_mode", "fixed".into()),
                ("referral_bonus_percent", 5i64.into()),
                ("referral_bonus_max", 0i64.into()),
                ("referral_reward_destination", "wallet".into()),
                ("referral_withdraw_enabled", false.into()),
                ("referral_withdraw_min", 50000i64.into()),
                ("referral_transfer_enabled", true.into()),
            ],
        )
        .await?;
        let row = fetch_model::<ReferralSettings>(db, &mut tx, "WHERE id = ?", vec![id.into()]).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(row)
    };
    match result.await {
        Ok(row) => row,
        Err(err) => {
            tracing::error!("Error creating default referral settings: {err}");
            None
        }
    }
}

pub async fn update_settings(db: &Db, values: Vec<(&str, SqlValue)>) -> Option<ReferralSettings> {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let Some(settings) = fetch_model::<ReferralSettings>(db, &mut tx, "", vec![]).await? else {
            return Ok(None);
        };
        let set: Vec<_> = values
            .into_iter()
            .filter(|(key, _)| ReferralSettings::column_kind(key).is_some())
            .collect();
        db::update::<ReferralSettings>(db, &mut tx, set, "WHERE id = ?", vec![settings.id.into()]).await?;
        let row =
            fetch_model::<ReferralSettings>(db, &mut tx, "WHERE id = ?", vec![settings.id.into()]).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(row)
    };
    match result.await {
        Ok(row) => row,
        Err(err) => {
            tracing::error!("Error updating referral settings: {err}");
            None
        }
    }
}

pub async fn toggle_referral_system(db: &Db) -> Option<bool> {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let Some(settings) = fetch_model::<ReferralSettings>(db, &mut tx, "", vec![]).await? else {
            return Ok(None);
        };
        let enabled = !settings.referral_enabled;
        db::update::<ReferralSettings>(
            db,
            &mut tx,
            vec![("referral_enabled", enabled.into())],
            "WHERE id = ?",
            vec![settings.id.into()],
        )
        .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Some(enabled))
    };
    match result.await {
        Ok(value) => value,
        Err(err) => {
            tracing::error!("Error toggling referral system: {err}");
            None
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct ReferrerStats {
    pub referral_count: i64,
    pub total_earnings: i64,
}

pub async fn get_user_stats(db: &Db, user_id: i64) -> ReferrerStats {
    let sql = format!(
        "SELECT COUNT(id), {} FROM referral_rewards WHERE referrer_id = ?",
        int_aggregate(db.dialect(), "SUM(reward_amount)")
    );
    let result = async {
        let row = sqlx::query(&db.sql(&sql))
            .bind(user_id)
            .fetch_one(db.pool())
            .await?;
        Ok::<_, sqlx::Error>(ReferrerStats {
            referral_count: get_opt_i64_at(&row, 0)?.unwrap_or(0),
            total_earnings: get_opt_i64_at(&row, 1)?.unwrap_or(0),
        })
    };
    match result.await {
        Ok(stats) => stats,
        Err(err) => {
            tracing::error!("Error getting referral user stats: {err}");
            ReferrerStats::default()
        }
    }
}

pub async fn get_total_referral_earnings(db: &Db, user_id: i64) -> i64 {
    get_user_stats(db, user_id).await.total_earnings
}

pub async fn get_referral_count(db: &Db, user_id: i64) -> i64 {
    get_user_stats(db, user_id).await.referral_count
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct RewardPeriodStats {
    pub count: i64,
    pub reward_sum: i64,
    pub bonus_sum: i64,
}

pub async fn get_period_stats(db: &Db, start_ts: i64, end_ts: Option<i64>) -> RewardPeriodStats {
    let dialect = db.dialect();
    let mut sql = format!(
        "SELECT COUNT(*), {}, {} FROM referral_rewards WHERE {} AND created_at >= ?",
        int_aggregate(dialect, "SUM(reward_amount)"),
        int_aggregate(dialect, "SUM(bonus_amount)"),
        paid_in()
    );
    let mut binds = paid_binds();
    binds.push(start_ts.into());
    if let Some(end) = end_ts {
        sql.push_str(" AND created_at < ?");
        binds.push(end.into());
    }
    let result = async {
        let row = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
            .fetch_one(db.pool())
            .await?;
        Ok::<_, sqlx::Error>(RewardPeriodStats {
            count: get_opt_i64_at(&row, 0)?.unwrap_or(0),
            reward_sum: get_opt_i64_at(&row, 1)?.unwrap_or(0),
            bonus_sum: get_opt_i64_at(&row, 2)?.unwrap_or(0),
        })
    };
    match result.await {
        Ok(stats) => stats,
        Err(err) => {
            tracing::error!("Error getting referral period stats: {err}");
            RewardPeriodStats::default()
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct RewardDashboardStats {
    pub today: i64,
    pub yesterday: i64,
    pub all_time: i64,
    pub count_today: i64,
    pub count_yesterday: i64,
    pub count_all: i64,
}

pub async fn get_dashboard_stats(db: &Db, today_ts: i64, yesterday_ts: i64) -> RewardDashboardStats {
    let dialect = db.dialect();
    let paid = paid_in();
    let sum = |cond: &str, then: &str| {
        int_aggregate(dialect, &format!("SUM(CASE WHEN {cond} THEN {then} ELSE 0 END)"))
    };
    let today = format!("{paid} AND created_at >= ?");
    let yesterday = format!("{paid} AND created_at >= ? AND created_at < ?");
    let sql = format!(
        "SELECT {}, {}, {}, {}, {}, {} FROM referral_rewards",
        sum(&today, "reward_amount"),
        sum(&yesterday, "reward_amount"),
        sum(&paid, "reward_amount"),
        sum(&today, "1"),
        sum(&yesterday, "1"),
        sum(&paid, "1"),
    );
    let mut binds = Vec::new();
    for _ in 0..2 {
        binds.extend(paid_binds());
        binds.push(SqlValue::from(today_ts));
        binds.extend(paid_binds());
        binds.push(yesterday_ts.into());
        binds.push(today_ts.into());
        binds.extend(paid_binds());
    }
    let result = async {
        let row = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
            .fetch_one(db.pool())
            .await?;
        let at = |index| get_opt_i64_at(&row, index).map(|v| v.unwrap_or(0));
        Ok::<_, sqlx::Error>(RewardDashboardStats {
            today: at(0)?,
            yesterday: at(1)?,
            all_time: at(2)?,
            count_today: at(3)?,
            count_yesterday: at(4)?,
            count_all: at(5)?,
        })
    };
    match result.await {
        Ok(stats) => stats,
        Err(err) => {
            tracing::error!("Error getting referral dashboard stats: {err}");
            RewardDashboardStats::default()
        }
    }
}

pub async fn is_referral_enabled(db: &Db) -> bool {
    get_settings(db).await.is_some_and(|s| s.referral_enabled)
}

pub async fn get_referral_settings(db: &Db) -> Option<ReferralSettings> {
    get_settings(db).await
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RewardOverrides {
    pub reward_amount: Option<i64>,
    pub bonus_amount: Option<i64>,
    pub base_amount: Option<i64>,
    pub reward_percent: Option<i64>,
    pub bonus_percent: Option<i64>,
}

pub async fn process_referral_reward(
    db: &Db,
    referrer_id: i64,
    referred_id: i64,
    transaction_id: Option<i64>,
    overrides: RewardOverrides,
) -> (bool, &'static str) {
    let Some(settings) = get_referral_settings(db).await.filter(|s| s.referral_enabled) else {
        return (false, "Referral system is disabled");
    };
    let reward_amount = overrides
        .reward_amount
        .unwrap_or(settings.referral_reward_amount)
        .max(0);
    let bonus_amount = overrides
        .bonus_amount
        .unwrap_or(settings.referral_bonus_amount)
        .max(0);
    let to_earnings = settings.referral_reward_destination == "earnings";
    let result: DbResult<bool> = async {
        let mut tx = db.pool().begin().await?;
        let exists = sqlx::query(
            &db.sql("SELECT id FROM referral_rewards WHERE referrer_id = ? AND referred_id = ? LIMIT ?"),
        )
        .bind(referrer_id)
        .bind(referred_id)
        .bind(1i64)
        .fetch_optional(&mut *tx)
        .await?;
        if exists.is_some() {
            return Ok(false);
        }
        db::insert::<ReferralReward>(
            db,
            &mut tx,
            vec![
                ("referrer_id", referrer_id.into()),
                ("referred_id", referred_id.into()),
                ("reward_amount", reward_amount.into()),
                ("bonus_amount", bonus_amount.into()),
                ("transaction_id", transaction_id.into()),
                ("created_at", now_secs().into()),
                (
                    "status",
                    if to_earnings { "available" } else { "completed" }.into(),
                ),
                ("base_amount", overrides.base_amount.into()),
                ("reward_percent", overrides.reward_percent.into()),
                ("bonus_percent", overrides.bonus_percent.into()),
            ],
        )
        .await?;
        if reward_amount != 0 && !to_earnings {
            wallet_ledger::shift(
                db,
                &mut tx,
                referrer_id,
                reward_amount,
                &Change::new(Reason::Referral).about("referred_user", referred_id),
            )
            .await?;
        }
        if bonus_amount != 0 {
            wallet_ledger::shift(
                db,
                &mut tx,
                referred_id,
                bonus_amount,
                &Change::new(Reason::Referral).about("referrer", referrer_id),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }
    .await;
    match result {
        Ok(true) => (true, "Referral reward processed successfully"),
        Ok(false) => (false, "Referral already processed"),
        Err(err) if is_integrity_error(&err) => {
            tracing::warn!("Referral reward insert rejected for {referrer_id} -> {referred_id}: {err}");
            (false, "Referral already processed")
        }
        Err(err) => {
            tracing::error!("Error processing referral reward: {err}");
            (false, "Failed to process referral reward")
        }
    }
}

pub async fn get_user_referral_stats(db: &Db, user_id: i64) -> ReferrerStats {
    get_user_stats(db, user_id).await
}
