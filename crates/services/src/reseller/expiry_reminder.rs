use std::collections::HashMap;

use pgb_core::time::now_secs;
use pgb_domain::format::dates::{DateInput, timestamp_to_persian_expiry};
use pgb_domain::models::{Panels, ResellerAccount, ResellerPlan};
use pgb_domain::repo::{panels, reseller_accounts, reseller_plans, settings};
use serde_json::{Map, Value};

use super::accounts::grace_seconds;
use super::logging::{EVENT_EXPIRY_REMINDER, ResellerLog, send_reseller_log};
use super::manage::{ACTION_RENEW, account_actions};
use super::notify::send_markdown;
use crate::Ctx;
use crate::bot_reseller::notify::{bot_text, callback_button};

pub const ENABLED_KEY: &str = "reseller_expiry_reminder";
pub const DAYS_KEY: &str = "reseller_expiry_reminder_days";
pub const DEFAULT_DAYS: [i64; 2] = [3, 1];
pub const MAX_DAY: i64 = 60;
const MAX_LEVELS: usize = 5;
const DAY: i64 = 86_400;
const TEXT_KEY: &str = "reseller_expiry_reminder";
const STATE_KEY: &str = "expiry_reminder";

pub fn normalize_days(days: impl IntoIterator<Item = i64>) -> Vec<i64> {
    let mut days: Vec<i64> = days
        .into_iter()
        .filter(|day| (1..=MAX_DAY).contains(day))
        .collect();
    days.sort_unstable_by(|a, b| b.cmp(a));
    days.dedup();
    days.truncate(MAX_LEVELS);
    days
}

pub fn stored_days(value: Option<&Value>) -> Vec<i64> {
    match value {
        Some(Value::Array(items)) => normalize_days(items.iter().filter_map(Value::as_i64)),
        _ => DEFAULT_DAYS.to_vec(),
    }
}

fn due_level(account: &ResellerAccount, plan: Option<&ResellerPlan>, days: &[i64]) -> Option<i64> {
    let expiry = account.expiration_time?;
    let left = expiry - now_secs();
    if left <= 0 {
        return None;
    }
    let plan_days = plan.map_or(0, |plan| plan.duration);
    let level = days
        .iter()
        .copied()
        .filter(|day| left <= day * DAY && (plan_days <= 0 || *day < plan_days))
        .min()?;
    let state = reseller_accounts::load_billing_state(account.billing_state.as_deref());
    let sent = state
        .get(STATE_KEY)
        .filter(|sent| sent.get("exp").and_then(Value::as_i64) == Some(expiry))
        .and_then(|sent| sent.get("day").and_then(Value::as_i64));
    sent.is_none_or(|sent| sent > level).then_some(level)
}

async fn remind(
    ctx: &Ctx,
    account: &ResellerAccount,
    panel: Option<&Panels>,
    plan: Option<&ResellerPlan>,
    level: i64,
    grace_days: i64,
) -> anyhow::Result<bool> {
    let expiry = account.expiration_time.unwrap_or(0);
    let left = (expiry - now_secs()).max(0);
    let text = bot_text(
        ctx,
        account.telegram_id,
        TEXT_KEY,
        &[
            ("username", account.username.clone()),
            ("days", ((left + DAY - 1) / DAY).max(1).to_string()),
            (
                "date",
                timestamp_to_persian_expiry(DateInput::Timestamp(expiry as f64))?,
            ),
            ("grace", grace_days.to_string()),
        ],
    )
    .await;
    let buttons = if account_actions(account, panel, plan).contains(ACTION_RENEW) {
        let data = format!("ResellerAccount_renew:{}", account.code);
        Some(vec![vec![
            callback_button(ctx, account.telegram_id, "in.rs.renew", &data).await,
        ]])
    } else {
        None
    };
    if let Err(err) = send_markdown(ctx, account.telegram_id, &text, buttons).await {
        tracing::warn!(
            "reseller expiry reminder failed user={} account={}: {err}",
            account.telegram_id,
            account.code
        );
        return Ok(false);
    }
    let mut updates = Map::new();
    updates.insert(STATE_KEY.into(), serde_json::json!({"exp": expiry, "day": level}));
    reseller_accounts::patch_billing_state(&ctx.app.db, account.code, Some(&updates), &[], vec![]).await;
    let mut data = Map::new();
    data.insert("days_before".into(), level.into());
    data.insert("expiration_time".into(), expiry.into());
    send_reseller_log(
        ctx,
        ResellerLog {
            title: "admin_logs.reseller_expiry_reminder",
            account: Some(account),
            event: Some(EVENT_EXPIRY_REMINDER),
            data: Some(data),
            ..ResellerLog::default()
        },
    )
    .await?;
    Ok(true)
}

pub async fn run_reseller_expiry_reminder(ctx: &Ctx) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let Some(settings) = settings::get_settings(db)
        .await
        .filter(|settings| settings.flag("reseller_sale_mode"))
    else {
        return Ok(());
    };
    if settings.get(ENABLED_KEY).is_some() && !settings.flag(ENABLED_KEY) {
        return Ok(());
    }
    let days = stored_days(settings.get(DAYS_KEY).as_ref());
    let Some(longest) = days.first() else {
        return Ok(());
    };

    let now = now_secs();
    let accounts = reseller_accounts::get_accounts_expiring_between(db, now, now + longest * DAY).await;
    let grace_days = grace_seconds(Some(&settings)) / DAY;
    let mut plans: HashMap<i64, Option<ResellerPlan>> = HashMap::new();
    let mut sent = 0;
    for account in &accounts {
        let plan_id = account.plan_id.unwrap_or(0);
        if plan_id != 0 && !plans.contains_key(&plan_id) {
            plans.insert(plan_id, reseller_plans::get_plan(db, plan_id).await);
        }
        let plan = plans.get(&plan_id).and_then(Option::as_ref);
        let Some(level) = due_level(account, plan, &days) else {
            continue;
        };
        let result = async {
            let panel = panels::get_panel_by_code(db, account.panel_code).await?;
            remind(ctx, account, panel.as_ref(), plan, level, grace_days).await
        }
        .await;
        match result {
            Ok(done) => sent += i64::from(done),
            Err(err) => tracing::error!(
                "reseller expiry reminder failed account={}: {err:#}",
                account.code
            ),
        }
    }
    if sent > 0 {
        tracing::info!(
            "[JOB] reseller_expiry_reminder | accounts={}, sent={sent}",
            accounts.len()
        );
    }
    Ok(())
}
