use std::collections::HashMap;

use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n};
use pgb_core::time::now_secs;
use pgb_domain::models::{ResellerAccount, ResellerPlan};
use pgb_domain::pyfmt::py_round;
use pgb_domain::repo::{reseller_billing_snapshots, reseller_plans};

use super::pricing::resolve_live_unit_price;
use crate::Ctx;

pub const USAGE_WINDOW_SECONDS: i64 = 24 * 3600;
pub const BURNING_MODES: [&str; 2] = ["hourly", "usage"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Runway {
    pub balance: i64,
    pub burn_per_hour: f64,
    pub hours_left: Option<f64>,
}

pub fn burning_accounts(accounts: &[ResellerAccount]) -> Vec<&ResellerAccount> {
    accounts
        .iter()
        .filter(|a| a.status == "active" && BURNING_MODES.contains(&a.pricing_mode.as_str()))
        .collect()
}

fn set_rate(rates: &mut Vec<(i64, f64)>, code: i64, rate: f64) {
    match rates.iter_mut().find(|(existing, _)| *existing == code) {
        Some(entry) => entry.1 = rate,
        None => rates.push((code, rate)),
    }
}

pub async fn burn_rates(ctx: &Ctx, accounts: &[ResellerAccount]) -> Vec<(i64, f64)> {
    let db = &ctx.app.db;
    let active = burning_accounts(accounts);
    let mut rates: Vec<(i64, f64)> = Vec::new();

    let mut plans: HashMap<Option<i64>, Option<ResellerPlan>> = HashMap::new();
    for account in &active {
        if account.pricing_mode != "hourly" {
            continue;
        }
        if let Some(plan_id) = account.plan_id.filter(|id| *id != 0)
            && !plans.contains_key(&Some(plan_id))
        {
            plans.insert(Some(plan_id), reseller_plans::get_plan(db, plan_id).await);
        }
        let plan = plans.get(&account.plan_id).and_then(Option::as_ref);
        set_rate(&mut rates, account.code, resolve_live_unit_price(plan));
    }

    let usage_codes: Vec<i64> = active
        .iter()
        .filter(|a| a.pricing_mode == "usage")
        .map(|a| a.code)
        .collect();
    if !usage_codes.is_empty() {
        let totals =
            reseller_billing_snapshots::sum_billed_since(db, &usage_codes, now_secs() - USAGE_WINDOW_SECONDS)
                .await;
        for code in usage_codes {
            let total = totals.get(&code).copied().unwrap_or(0);
            set_rate(&mut rates, code, total as f64 / 24.0);
        }
    }
    rates
}

pub fn runway_from_burn(balance: i64, burn: f64) -> Runway {
    let hours_left = (burn > 0.0).then(|| (balance as f64 / burn).max(0.0));
    Runway {
        balance,
        burn_per_hour: burn,
        hours_left,
    }
}

pub async fn estimate_runway(ctx: &Ctx, balance: i64, accounts: &[ResellerAccount]) -> Runway {
    let rates = burn_rates(ctx, accounts).await;
    let burn = rates.iter().map(|(_, rate)| rate).sum();
    runway_from_burn(balance, burn)
}

pub async fn estimate_runways(
    ctx: &Ctx,
    accounts: &[ResellerAccount],
    balances: &HashMap<i64, i64>,
) -> Vec<(i64, Runway)> {
    let rates = burn_rates(ctx, accounts).await;
    let mut burn_by_user: Vec<(i64, f64)> = Vec::new();
    for account in burning_accounts(accounts) {
        let rate = rates
            .iter()
            .find(|(code, _)| *code == account.code)
            .map_or(0.0, |(_, rate)| *rate);
        match burn_by_user
            .iter_mut()
            .find(|(user, _)| *user == account.telegram_id)
        {
            Some(entry) => entry.1 += rate,
            None => burn_by_user.push((account.telegram_id, 0.0 + rate)),
        }
    }
    burn_by_user
        .into_iter()
        .map(|(telegram_id, burn)| {
            let balance = balances.get(&telegram_id).copied().unwrap_or(0);
            (telegram_id, runway_from_burn(balance, burn))
        })
        .collect()
}

pub fn format_runway(hours_left: Option<f64>) -> String {
    format_runway_in(hours_left, DEFAULT_LANGUAGE)
}

pub fn format_runway_in(hours_left: Option<f64>, lang: &str) -> String {
    let Some(hours) = hours_left else {
        return "—".into();
    };
    let (key, count) = if hours < 1.0 {
        ("format.minutes", py_round(hours * 60.0).max(1))
    } else if hours < 48.0 {
        ("format.hours", py_round(hours))
    } else {
        ("format.days", py_round(hours / 24.0))
    };
    I18n::global().t(key, Some(lang), &[("count", &count)])
}
