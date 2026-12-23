use std::collections::HashMap;

use pgb_core::time::now_secs;
use pgb_domain::db::SqlValue;
use pgb_domain::models::consts::bot_reseller::{DISABLED_BY_SYSTEM, RESELLER_ACTIVE, RESELLER_FROZEN};
use pgb_domain::models::{BotReseller, BotResellerGrant, BotResellerService, BotResellerUser};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::bot_reseller as repo;
use pgb_domain::repo::settings;

use super::{notify, panel as panel_api};
use crate::panels::load_panel;
use crate::{Ctx, LogText};

pub const MIN_START_KEY: &str = "bot_reseller_min_start_balance";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrantTerms {
    pub price_per_gb: i64,
    pub max_users: i64,
    pub max_user_gb: f64,
    pub max_user_days: i64,
}

pub fn grant_terms(grant: &BotResellerGrant, service: &BotResellerService) -> GrantTerms {
    GrantTerms {
        price_per_gb: grant.price_per_gb.unwrap_or(service.price_per_gb),
        max_users: grant.max_users.unwrap_or(service.max_users),
        max_user_gb: grant.max_user_gb.unwrap_or(service.max_user_gb),
        max_user_days: grant.max_user_days.unwrap_or(service.max_user_days),
    }
}

pub async fn min_start_balance(ctx: &Ctx) -> i64 {
    settings::get_settings(&ctx.app.db)
        .await
        .and_then(|settings| settings.get_i64(MIN_START_KEY))
        .unwrap_or(0)
        .max(0)
}

pub fn start_short(balance: i64, minimum: i64, live_users: i64) -> i64 {
    if live_users > 0 {
        0
    } else {
        (minimum - balance).clamp(0, minimum)
    }
}

pub async fn prices_for(ctx: &Ctx, reseller_id: i64) -> anyhow::Result<HashMap<i64, f64>> {
    let db = &ctx.app.db;
    let grants = repo::list_grants(db, Some(reseller_id), None, None).await?;
    let service_ids: Vec<i64> = grants.iter().map(|grant| grant.service_id).collect();
    let services = repo::get_services(db, &service_ids).await?;
    let mut prices = HashMap::new();
    for grant in &grants {
        if let Some(service) = services.get(&grant.service_id) {
            prices.insert(grant.service_id, grant_terms(grant, service).price_per_gb as f64);
        }
    }
    Ok(prices)
}

async fn switch_users(
    ctx: &Ctx,
    reseller: &BotReseller,
    enabled: bool,
    mark: &str,
    only_marked: bool,
) -> anyhow::Result<i64> {
    let db = &ctx.app.db;
    let wanted = only_marked.then_some(mark);
    let users = repo::list_users(db, reseller.id, None).await?;
    let mut by_panel: Vec<(i64, Vec<BotResellerUser>)> = Vec::new();
    for user in users
        .into_iter()
        .filter(|user| user.disabled_by.as_deref() == wanted)
    {
        match by_panel.iter_mut().find(|(code, _)| *code == user.panel_code) {
            Some((_, group)) => group.push(user),
            None => by_panel.push((user.panel_code, vec![user])),
        }
    }
    let mut switched = 0;
    for (panel_code, panel_users) in by_panel {
        let Some(mut panel) = load_panel(ctx, panel_code).await? else {
            continue;
        };
        let panel_users = panel_api::keep_live_users(ctx, &mut panel, panel_users).await?;
        let panel_ids: Vec<i64> = panel_users.iter().map(|u| u.panel_user_id).collect();
        panel_api::bulk_set_enabled(ctx, &mut panel, &panel_ids, enabled).await?;
        let row_ids: Vec<i64> = panel_users.iter().map(|u| u.id).collect();
        let value = (!enabled).then_some(mark);
        repo::set_disabled_by(db, &row_ids, value).await?;
        switched += panel_users.len() as i64;
    }
    Ok(switched)
}

async fn update_reseller(ctx: &Ctx, reseller_id: i64, values: Vec<(&str, SqlValue)>) {
    repo::update_reseller(&ctx.app.db, reseller_id, values).await;
}

pub async fn freeze(ctx: &Ctx, reseller: &BotReseller, balance: i64) -> anyhow::Result<()> {
    let count = switch_users(ctx, reseller, false, DISABLED_BY_SYSTEM, false).await?;
    update_reseller(
        ctx,
        reseller.id,
        vec![
            ("status", RESELLER_FROZEN.into()),
            ("frozen_at", now_secs().into()),
        ],
    )
    .await;
    notify::notify_reseller(
        ctx,
        reseller.telegram_id,
        "bot_reseller_frozen",
        false,
        &[("count", count.to_string()), ("balance", fmt_int_commas(balance))],
    )
    .await;
    let minimum = min_start_balance(ctx).await;
    if minimum > 0 {
        notify::notify_reseller(
            ctx,
            reseller.telegram_id,
            "bot_reseller_min_restart",
            false,
            &[("amount", fmt_int_commas(minimum))],
        )
        .await;
    }
    notify::log_event(
        ctx,
        LogText::t(
            "admin_logs.bot_reseller_frozen",
            &[("user_id", &reseller.telegram_id), ("count", &count)],
        ),
    )
    .await;
    Ok(())
}

pub async fn unfreeze(ctx: &Ctx, reseller: &BotReseller) -> anyhow::Result<()> {
    let count = switch_users(ctx, reseller, true, DISABLED_BY_SYSTEM, true).await?;
    update_reseller(
        ctx,
        reseller.id,
        vec![
            ("status", RESELLER_ACTIVE.into()),
            ("frozen_at", None::<i64>.into()),
            ("warned_hours", None::<i64>.into()),
        ],
    )
    .await;
    notify::notify_reseller(
        ctx,
        reseller.telegram_id,
        "bot_reseller_unfrozen",
        true,
        &[("count", count.to_string())],
    )
    .await;
    Ok(())
}
