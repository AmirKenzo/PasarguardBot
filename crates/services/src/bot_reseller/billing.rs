use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

use pgb_core::time::now_secs;
use pgb_domain::models::BotReseller;
use pgb_domain::models::BotResellerUser;
use pgb_domain::models::consts::bot_reseller::{RESELLER_ACTIVE, RESELLER_FROZEN};
use pgb_domain::pyfmt::{fmt_int_commas, py_round};
use pgb_domain::repo::bot_reseller::{self as repo, UsageReading};

use super::{core, notify, panel as panel_api};
use crate::panels::load_panel;
use crate::{Ctx, LogText};

pub const WARN_LEVELS_HOURS: [i64; 2] = [24, 3];

#[derive(Debug, Default)]
struct RunStats {
    users: usize,
    charged_resellers: u64,
    charged_total: i64,
    frozen: u64,
    unfrozen: u64,
    gone: u64,
    failed_users: usize,
    errors: u64,
}

type Readings = HashMap<i64, HashMap<i64, UsageReading>>;

async fn read_counters(ctx: &Ctx, stats: &mut RunStats) -> anyhow::Result<Readings> {
    let db = &ctx.app.db;
    let users = repo::live_users(db).await?;
    stats.users = users.len();
    let mut by_panel: Vec<(i64, Vec<BotResellerUser>)> = Vec::new();
    for user in users {
        match by_panel.iter_mut().find(|(code, _)| *code == user.panel_code) {
            Some((_, group)) => group.push(user),
            None => by_panel.push((user.panel_code, vec![user])),
        }
    }

    let mut counters = Readings::new();
    let now = now_secs();
    for (panel_code, panel_users) in by_panel {
        let Some(mut panel) = load_panel(ctx, panel_code).await? else {
            stats.failed_users += panel_users.len();
            continue;
        };
        let ids: Vec<i64> = panel_users.iter().map(|u| u.panel_user_id).collect();
        let (found, failed) = panel_api::fetch_users(ctx, &mut panel, &ids, true).await;
        stats.failed_users += failed.len();
        for user in panel_users {
            if failed.contains(&user.panel_user_id) {
                continue;
            }
            let Some(panel_user) = found
                .get(&user.panel_user_id)
                .filter(|panel_user| panel_api::is_same_user(&user, panel_user))
            else {
                repo::update_user(db, user.id, vec![("deleted_at", now.into())]).await;
                stats.gone += 1;
                notify::log_event(
                    ctx,
                    LogText::t(
                        "admin_logs.bot_reseller_user_gone",
                        &[("username", &user.username), ("reseller_id", &user.reseller_id)],
                    ),
                )
                .await;
                continue;
            };
            let reading = UsageReading {
                counter: panel_api::traffic_counter(panel_user),
                baseline: user.baseline_bytes,
            };
            counters
                .entry(user.reseller_id)
                .or_default()
                .insert(user.id, reading);
        }
    }
    Ok(counters)
}

async fn warn_low_balance(ctx: &Ctx, reseller: &BotReseller, balance: i64) -> anyhow::Result<()> {
    let totals = repo::usage_totals(&ctx.app.db, now_secs() - 86_400, Some(reseller.id)).await?;
    let spent_24h = totals.get(&reseller.id).map_or(0.0, |(_, amount)| *amount);
    let burn_per_hour = spent_24h / 24.0;
    if burn_per_hour <= 0.0 {
        return Ok(());
    }
    let hours_left = balance as f64 / burn_per_hour;
    let mut levels = WARN_LEVELS_HOURS;
    levels.sort_unstable();
    let Some(level) = levels.into_iter().find(|h| hours_left <= *h as f64) else {
        if reseller.warned_hours.is_some() {
            set_warned_hours(ctx, reseller.id, None).await;
        }
        return Ok(());
    };
    if reseller.warned_hours.is_some_and(|warned| warned <= level) {
        return Ok(());
    }
    set_warned_hours(ctx, reseller.id, Some(level)).await;
    notify::notify_reseller(
        ctx,
        reseller.telegram_id,
        "bot_reseller_low_balance",
        true,
        &[
            ("balance", fmt_int_commas(balance)),
            ("hours", py_round(hours_left).max(1).to_string()),
        ],
    )
    .await;
    Ok(())
}

async fn set_warned_hours(ctx: &Ctx, reseller_id: i64, level: Option<i64>) {
    repo::update_reseller(&ctx.app.db, reseller_id, vec![("warned_hours", level.into())]).await;
}

fn restart_short_told() -> MutexGuard<'static, HashMap<i64, i64>> {
    static TOLD: LazyLock<Mutex<HashMap<i64, i64>>> = LazyLock::new(Mutex::default);
    TOLD.lock().unwrap_or_else(|poison| poison.into_inner())
}

async fn notify_restart_short(ctx: &Ctx, reseller: &BotReseller, balance: i64, resume_at: i64) {
    if restart_short_told().insert(reseller.id, balance) == Some(balance) {
        return;
    }
    notify::notify_reseller(
        ctx,
        reseller.telegram_id,
        "bot_reseller_min_restart",
        true,
        &[("amount", fmt_int_commas(resume_at))],
    )
    .await;
}

async fn bill_reseller(
    ctx: &Ctx,
    reseller: &BotReseller,
    balances: &HashMap<i64, i64>,
    counters: &Readings,
    resume_at: i64,
    stats: &mut RunStats,
) -> anyhow::Result<()> {
    let mut balance = balances.get(&reseller.telegram_id).copied().unwrap_or(0);
    let user_counters = counters.get(&reseller.id).filter(|c| !c.is_empty());
    if let Some(user_counters) = user_counters {
        let prices = core::prices_for(ctx, reseller.id).await?;
        let result = repo::apply_usage(&ctx.app.db, reseller.id, user_counters, &prices, None).await;
        if !result.ok {
            stats.errors += 1;
            return Ok(());
        }
        balance = result.balance;
        if result.charged != 0 {
            stats.charged_resellers += 1;
            stats.charged_total += result.charged;
        }
    }

    if reseller.status == RESELLER_ACTIVE && balance <= 0 {
        if user_counters.is_some() {
            core::freeze(ctx, reseller, balance).await?;
            stats.frozen += 1;
        }
    } else if reseller.status == RESELLER_FROZEN && balance >= resume_at {
        core::unfreeze(ctx, reseller).await?;
        restart_short_told().remove(&reseller.id);
        stats.unfrozen += 1;
    } else if reseller.status == RESELLER_FROZEN && balance > 0 {
        notify_restart_short(ctx, reseller, balance, resume_at).await;
    } else if reseller.status == RESELLER_ACTIVE && user_counters.is_some() {
        warn_low_balance(ctx, reseller, balance).await?;
    }
    Ok(())
}

pub async fn run_bot_reseller_billing(ctx: &Ctx) -> anyhow::Result<()> {
    let started = Instant::now();
    let mut stats = RunStats::default();

    let counters = match read_counters(ctx, &mut stats).await {
        Ok(counters) => counters,
        Err(err) => {
            tracing::error!("bot reseller billing read failed: {err:#}");
            return Ok(());
        }
    };

    let resellers = repo::list_resellers(&ctx.app.db, None).await?;
    let telegram_ids: Vec<i64> = resellers.iter().map(|r| r.telegram_id).collect();
    let balances = repo::balances(&ctx.app.db, &telegram_ids).await?;
    let resume_at = core::min_start_balance(ctx).await.max(1);
    for reseller in &resellers {
        if let Err(err) = bill_reseller(ctx, reseller, &balances, &counters, resume_at, &mut stats).await {
            stats.errors += 1;
            tracing::error!("bot reseller billing failed reseller={}: {err:#}", reseller.id);
        }
    }

    tracing::info!(
        "[JOB] bot_reseller_billing | duration={:.2}s, users={}, charged_resellers={}, charged={}, \
         frozen={}, unfrozen={}, gone={}, unread={}, errors={}",
        started.elapsed().as_secs_f64(),
        stats.users,
        stats.charged_resellers,
        stats.charged_total,
        stats.frozen,
        stats.unfrozen,
        stats.gone,
        stats.failed_users,
        stats.errors
    );
    Ok(())
}
