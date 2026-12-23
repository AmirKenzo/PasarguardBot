use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Instant;

use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, fa, fa_with};
use pgb_core::time::now_secs;
use pgb_domain::format::traffic::{format_size, format_size_in};
use pgb_domain::models::{ResellerAccount, ResellerPlan, Settings};
use pgb_domain::pyfmt::{fmt_int_commas, py_round, py_round_ndigits};
use pgb_domain::repo::reseller_billing_snapshots::{
    self as snapshots, USAGE_DEBT, USAGE_INSUFFICIENT, USAGE_STALE, UsageChargeResult,
};
use pgb_domain::repo::{reseller_accounts, reseller_events, reseller_plans, settings, user};
use pgb_panel::models::{AdminAccountStatus, AdminDetails, AdminModify};
use serde_json::{Map, Value};

use super::accounts::grace_seconds;
use super::logging::{
    EVENT_EXPIRE, EVENT_PURGE, EVENT_REACTIVATE, EVENT_SUSPEND, ResellerLog, reason_line, send_reseller_log,
};
use super::notify::notify_user;
use super::panel_sync::purge_reseller_from_panel;
use super::pricing::resolve_live_unit_price;
use super::usage_cap::{CapNotice, USAGE_CAPPED_STATUS, apply_usage_cap_suspend};
use super::usage_meter::{usage_charge, usage_delta};
use super::{json_to_float, json_to_int, json_truthy};
use crate::panels::admins::{
    activate_reseller_admin, find_admin_by_username, get_reseller_admin, get_reseller_admins_by_id,
    modify_reseller_admin, suspend_reseller_admin,
};
use crate::panels::{Panel, load_all_panels, load_panel};
use crate::users::locks::with_reseller_account_lock;
use crate::{Ctx, LogText};

pub const BILLING_SNAPSHOT_RETENTION_DAYS: i64 = 90;
pub const EVENT_RETENTION_DAYS: i64 = 365;
const NOTIFY_CONTEXT: &str = "reseller billing";

static LAST_SNAPSHOT_CLEANUP_AT: AtomicI64 = AtomicI64::new(0);

type Plans = HashMap<i64, ResellerPlan>;

#[derive(Debug, Default)]
struct RunStats {
    hourly_accounts: usize,
    usage_accounts: usize,
    hourly_charged: u64,
    usage_charged: u64,
    suspended: u64,
    reactivated: u64,
    expired: u64,
    purged: u64,
    snapshots_purged: u64,
    errors: u64,
}

async fn resolve_plan(ctx: &Ctx, account: &ResellerAccount, plans: Option<&Plans>) -> Option<ResellerPlan> {
    let plan_id = account.plan_id.filter(|id| *id != 0)?;
    if let Some(plan) = plans.and_then(|plans| plans.get(&plan_id)) {
        return Some(plan.clone());
    }
    reseller_plans::get_plan(&ctx.app.db, plan_id).await
}

async fn load_plans<'a>(ctx: &Ctx, accounts: impl IntoIterator<Item = &'a ResellerAccount>) -> Plans {
    let plan_ids: BTreeSet<i64> = accounts
        .into_iter()
        .filter_map(|account| account.plan_id.filter(|id| *id != 0))
        .collect();
    let mut plans = Plans::new();
    for plan_id in plan_ids {
        if let Some(plan) = reseller_plans::get_plan(&ctx.app.db, plan_id).await {
            plans.insert(plan_id, plan);
        }
    }
    plans
}

async fn panels_by_code(ctx: &Ctx) -> anyhow::Result<HashMap<i64, Panel>> {
    Ok(load_all_panels(ctx)
        .await?
        .into_iter()
        .map(|panel| (panel.code(), panel))
        .collect())
}

async fn user_balance(ctx: &Ctx, telegram_id: i64) -> anyhow::Result<(bool, i64)> {
    let row = user::read_user(&ctx.app.db, telegram_id).await?;
    Ok((row.is_some(), row.and_then(|user| user.amount).unwrap_or(0)))
}

async fn update_status(ctx: &Ctx, code: i64, status: &str) {
    reseller_accounts::update_account(&ctx.app.db, code, vec![("status", status.into())]).await;
}

async fn patch_state(ctx: &Ctx, code: i64, updates: Map<String, Value>) {
    reseller_accounts::patch_billing_state(&ctx.app.db, code, Some(&updates), &[], vec![]).await;
}

async fn notify_usage_cap(account: &ResellerAccount, reason: &str) -> CapNotice<'static> {
    let cap_text = match account.usage_cap_bytes.filter(|cap| *cap != 0) {
        Some(cap) => format_size(Some(cap.into()), 0),
        None => "—".to_string(),
    };
    CapNotice {
        text: fa_with(
            "reseller_notice.capped",
            &[
                ("username", &account.username),
                ("reason", &reason),
                ("cap", &cap_text),
            ],
        ),
        context: NOTIFY_CONTEXT,
    }
}

async fn enforce_usage_cap(
    ctx: &Ctx,
    account: &mut ResellerAccount,
    panel: &mut Panel,
    used_traffic: i64,
    stats: &mut RunStats,
) -> anyhow::Result<bool> {
    let Some(cap) = account.usage_cap_bytes.filter(|cap| *cap != 0) else {
        return Ok(false);
    };
    if used_traffic < cap {
        return Ok(false);
    }
    if account.status == USAGE_CAPPED_STATUS {
        return Ok(true);
    }
    let cap_reason = move |lang: &str| {
        let cap = format_size_in(Some(cap.into()), 0, lang);
        I18n::global().t("admin_logs.reseller_reason_cap", Some(lang), &[("cap", &cap)])
    };
    let reason = cap_reason(DEFAULT_LANGUAGE);
    let notice = notify_usage_cap(account, &reason).await;
    let applied = apply_usage_cap_suspend(ctx, account, panel, cap_reason, Some(notice)).await?;
    if applied {
        stats.suspended += 1;
    }
    Ok(applied)
}

async fn suspend_account(
    ctx: &Ctx,
    account: &ResellerAccount,
    panel: &mut Panel,
    reason_key: &'static str,
    charge: i64,
    balance: Option<i64>,
    stats: &mut RunStats,
) -> anyhow::Result<()> {
    if account.status == "suspended" {
        return Ok(());
    }
    let reason = fa(reason_key);
    let disable = AdminModify {
        status: Some(AdminAccountStatus::Disabled),
        ..AdminModify::default()
    };
    if let Err(err) = modify_reseller_admin(ctx, panel, account.panel_admin_id, disable).await {
        tracing::error!("suspend reseller failed code={}: {err}", account.code);
        stats.errors += 1;
        return Ok(());
    }

    update_status(ctx, account.code, "suspended").await;
    stats.suspended += 1;
    let charge_line = if charge != 0 {
        fa_with(
            "reseller_notice.charge_line",
            &[("amount", &fmt_int_commas(charge))],
        )
    } else {
        String::new()
    };
    let balance_line = balance.map_or_else(String::new, |balance| {
        fa_with(
            "reseller_notice.balance_line",
            &[("balance", &fmt_int_commas(balance))],
        )
    });
    notify_user(
        ctx,
        account.telegram_id,
        &fa_with(
            "reseller_notice.suspended",
            &[
                ("username", &account.username),
                ("reason", &reason),
                ("charge", &charge_line),
                ("balance", &balance_line),
            ],
        ),
        NOTIFY_CONTEXT,
    )
    .await;

    let mut extra_lines = vec![reason_line(|lang| I18n::global().t(reason_key, Some(lang), &[]))];
    if charge != 0 {
        extra_lines.push(LogText::t(
            "admin_logs.reseller_usage_charge",
            &[("amount", &fmt_int_commas(charge))],
        ));
    }
    if let Some(balance) = balance {
        extra_lines.push(LogText::t(
            "admin_logs.reseller_current_balance",
            &[("balance", &fmt_int_commas(balance))],
        ));
    }
    let mut data = Map::new();
    data.insert("reason".into(), Value::from(reason));
    data.insert("charge".into(), Value::from(charge));
    data.insert("balance".into(), Value::from(balance));
    send_reseller_log(
        ctx,
        ResellerLog {
            title: "admin_logs.reseller_suspended",
            account: Some(account),
            extra_lines,
            event: Some(EVENT_SUSPEND),
            data: Some(data),
            ..ResellerLog::default()
        },
    )
    .await
}

async fn reactivate_account(
    ctx: &Ctx,
    account: &ResellerAccount,
    panel: &mut Panel,
    stats: &mut RunStats,
) -> anyhow::Result<()> {
    if !matches!(account.status.as_str(), "suspended" | "paused") {
        return Ok(());
    }
    if let Err(err) = activate_reseller_admin(ctx, panel, account.panel_admin_id).await {
        tracing::error!("reactivate reseller failed code={}: {err}", account.code);
        stats.errors += 1;
        return Ok(());
    }

    reseller_accounts::reset_billing_clock(
        &ctx.app.db,
        account.code,
        None,
        vec![("status", "active".into())],
    )
    .await;
    stats.reactivated += 1;
    notify_user(
        ctx,
        account.telegram_id,
        &fa_with("reseller_notice.reactivated", &[("username", &account.username)]),
        NOTIFY_CONTEXT,
    )
    .await;
    send_reseller_log(
        ctx,
        ResellerLog {
            title: "admin_logs.reseller_reactivated",
            account: Some(account),
            event: Some(EVENT_REACTIVATE),
            ..ResellerLog::default()
        },
    )
    .await
}

fn reactivation_balance_needed(account: &ResellerAccount, hourly_rate: i64) -> i64 {
    if account.pricing_mode == "hourly" && hourly_rate > 0 {
        return py_round(hourly_rate as f64 / 60.0).max(1);
    }
    1
}

#[allow(clippy::too_many_arguments)]
async fn record_hourly_charge(
    ctx: &Ctx,
    account: &ResellerAccount,
    state: &Map<String, Value>,
    next_billed_at: i64,
    carry: f64,
    charge: i64,
    minutes: i64,
    now: i64,
    hourly_rate: i64,
) -> anyhow::Result<&'static str> {
    let recorded = snapshots::record_hourly_charge(
        &ctx.app.db,
        account.code,
        state,
        next_billed_at,
        carry,
        charge,
        minutes,
        now,
        hourly_rate as f64,
    )
    .await?;
    Ok(recorded.status)
}

async fn process_hourly_account(
    ctx: &Ctx,
    account: &ResellerAccount,
    now: i64,
    stats: &mut RunStats,
    panel: Option<&mut Panel>,
    plan: Option<ResellerPlan>,
) -> anyhow::Result<()> {
    let state = reseller_accounts::load_billing_state(account.billing_state.as_deref());
    let last_billed = match state.get("last_billed_at").filter(|v| json_truthy(Some(v))) {
        Some(value) => json_to_int(value)?,
        None => account.createtime.filter(|ts| *ts != 0).unwrap_or(now),
    };
    let elapsed_seconds = (now - last_billed).max(0);
    if elapsed_seconds < 60 {
        return Ok(());
    }

    let plan = match plan {
        Some(plan) => Some(plan),
        None => resolve_plan(ctx, account, None).await,
    };
    let hourly_rate = resolve_live_unit_price(plan.as_ref()).trunc() as i64;
    if hourly_rate <= 0 {
        return Ok(());
    }

    let elapsed_minutes = elapsed_seconds / 60;
    let next_billed_at = last_billed + elapsed_minutes * 60;
    let carried = match state.get("hourly_carry").filter(|v| json_truthy(Some(v))) {
        Some(value) => json_to_float(value)?,
        None => 0.0,
    };
    let exact = (hourly_rate * elapsed_minutes) as f64 / 60.0 + carried;
    let charge = exact.trunc() as i64;
    let carry = py_round_ndigits(exact - charge as f64, 6);
    if charge <= 0 {
        let mut updates = Map::new();
        updates.insert("last_billed_at".into(), Value::from(next_billed_at));
        updates.insert("hourly_carry".into(), Value::from(carry));
        patch_state(ctx, account.code, updates).await;
        return Ok(());
    }

    let status = record_hourly_charge(
        ctx,
        account,
        &state,
        next_billed_at,
        carry,
        charge,
        elapsed_minutes,
        now,
        hourly_rate,
    )
    .await?;
    if status == USAGE_STALE {
        return Ok(());
    }
    if status == USAGE_INSUFFICIENT {
        let (_, balance) = user_balance(ctx, account.telegram_id).await?;
        let mut fetched = None;
        let panel = match panel {
            Some(panel) => panel,
            None => match fetched.insert(load_panel(ctx, account.panel_code).await?) {
                Some(panel) => panel,
                None => return Ok(()),
            },
        };
        return suspend_account(
            ctx,
            account,
            panel,
            "admin_logs.reseller_reason_hourly",
            charge,
            Some(balance),
            stats,
        )
        .await;
    }

    // Charges go to the ledger, not the log channel: one message a minute would flood it.
    stats.hourly_charged += 1;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn record_usage_charge(
    ctx: &Ctx,
    account: &ResellerAccount,
    used_traffic: i64,
    delta_bytes: i64,
    charge: i64,
    rate: f64,
    now: i64,
    period_start: Option<i64>,
    allow_debt: bool,
) -> anyhow::Result<UsageChargeResult> {
    Ok(snapshots::record_usage_charge(
        &ctx.app.db,
        account.code,
        account.billed_traffic,
        used_traffic,
        delta_bytes,
        charge,
        rate,
        now,
        period_start,
        allow_debt,
    )
    .await)
}

async fn process_usage_account(
    ctx: &Ctx,
    mut account: ResellerAccount,
    settings: &Settings,
    now: i64,
    stats: &mut RunStats,
    panel: &mut Panel,
    admin: Option<&AdminDetails>,
) -> anyhow::Result<()> {
    let plan = resolve_plan(ctx, &account, None).await;
    let Some(admin) = admin else {
        return Ok(());
    };

    let used_traffic = admin.used_traffic.unwrap_or(0);
    let delta_bytes = usage_delta(used_traffic, account.billed_traffic);

    let rate = resolve_live_unit_price(plan.as_ref());
    let (has_user, balance) = user_balance(ctx, account.telegram_id).await?;
    let reactivate_needed = reactivation_balance_needed(&account, 0);

    if delta_bytes <= 0 {
        if account.status == "suspended" && has_user && balance >= reactivate_needed {
            reactivate_account(ctx, &account, panel, stats).await?;
            match reseller_accounts::get_account(&ctx.app.db, account.code).await {
                Ok(current) => account = current,
                Err(_) => return Ok(()),
            }
        }
        enforce_usage_cap(ctx, &mut account, panel, used_traffic, stats).await?;
        return Ok(());
    }

    let charge = usage_charge(delta_bytes, rate);
    if charge <= 0 {
        enforce_usage_cap(ctx, &mut account, panel, used_traffic, stats).await?;
        return Ok(());
    }

    let state = reseller_accounts::load_billing_state(account.billing_state.as_deref());
    let period_start = match state.get("usage_billed_at").filter(|v| json_truthy(Some(v))) {
        Some(value) => Some(json_to_int(value)?),
        None => match snapshots::get_latest_snapshot(&ctx.app.db, account.code).await {
            Some(last) => Some(last.snapshot_at),
            None => account.createtime.filter(|ts| *ts != 0),
        },
    };
    let result = record_usage_charge(
        ctx,
        &account,
        used_traffic,
        delta_bytes,
        charge,
        rate,
        now,
        period_start,
        settings.flag("reseller_usage_debt"),
    )
    .await?;
    if result.status == USAGE_STALE {
        return Ok(());
    }
    if result.status == USAGE_DEBT || result.status == USAGE_INSUFFICIENT {
        return suspend_account(
            ctx,
            &account,
            panel,
            "admin_logs.reseller_reason_usage",
            charge,
            result.balance,
            stats,
        )
        .await;
    }

    stats.usage_charged += 1;
    enforce_usage_cap(ctx, &mut account, panel, used_traffic, stats).await?;
    Ok(())
}

fn group_by_panel(accounts: Vec<ResellerAccount>) -> Vec<(i64, Vec<ResellerAccount>)> {
    let mut grouped: Vec<(i64, Vec<ResellerAccount>)> = Vec::new();
    for account in accounts {
        match grouped.iter_mut().find(|(code, _)| *code == account.panel_code) {
            Some((_, group)) => group.push(account),
            None => grouped.push((account.panel_code, vec![account])),
        }
    }
    grouped
}

async fn try_reactivate_suspended(ctx: &Ctx, stats: &mut RunStats) -> anyhow::Result<()> {
    let accounts = reseller_accounts::get_accounts_by_status(&ctx.app.db, "suspended").await;
    if accounts.is_empty() {
        return Ok(());
    }
    let mut panels = panels_by_code(ctx).await?;
    let plans = load_plans(ctx, &accounts).await;

    for account in &accounts {
        if !matches!(account.pricing_mode.as_str(), "hourly" | "usage") {
            continue;
        }
        let Some(wallet) = user::read_user(&ctx.app.db, account.telegram_id).await? else {
            continue;
        };
        let amount = wallet.amount.unwrap_or(0);
        let Some(panel) = panels.get_mut(&account.panel_code) else {
            continue;
        };
        let plan = resolve_plan(ctx, account, Some(&plans)).await;
        let hourly_rate = resolve_live_unit_price(plan.as_ref()).trunc() as i64;
        let mut needed = reactivation_balance_needed(account, hourly_rate);

        if amount < needed {
            continue;
        }

        if account.pricing_mode == "usage" {
            // Require enough balance for the usage not billed yet, so the account doesn't flap.
            // One unreachable panel must not stop the billing of every other account.
            let admin = match get_reseller_admin(ctx, panel, account.panel_admin_id).await {
                Ok(Some(admin)) => admin,
                Ok(None) => continue,
                Err(err) => {
                    stats.errors += 1;
                    tracing::error!("reactivation check failed code={}: {err}", account.code);
                    continue;
                }
            };
            let used_traffic = admin.used_traffic.unwrap_or(0);
            let delta_bytes = usage_delta(used_traffic, account.billed_traffic);
            let pending = usage_charge(delta_bytes, resolve_live_unit_price(plan.as_ref()));
            needed = needed.max(if pending > 0 { pending } else { 1 });
            if amount < needed {
                continue;
            }
        }

        if let Err(err) = reactivate_account(ctx, account, panel, stats).await {
            stats.errors += 1;
            tracing::error!("reactivation failed code={}: {err}", account.code);
        }
    }
    Ok(())
}

async fn switch_off_for_expiry(ctx: &Ctx, panel: &mut Panel, account: &ResellerAccount) -> bool {
    match suspend_reseller_admin(ctx, panel, account.panel_admin_id).await {
        Ok(()) => return true,
        Err(err) => {
            tracing::error!("expire reseller suspend failed code={}: {err}", account.code)
        }
    }
    if account.panel_admin_id.is_none_or(|id| id == 0) {
        return true;
    }
    matches!(
        get_reseller_admin(ctx, panel, account.panel_admin_id).await,
        Ok(None)
    )
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Expiry {
    Expired,
    Renewed,
    Failed,
}

pub(crate) async fn expire_account(ctx: &Ctx, now: i64, account: &ResellerAccount) -> anyhow::Result<Expiry> {
    let still_expired = || async {
        match reseller_accounts::get_account(&ctx.app.db, account.code).await {
            Ok(current) if is_past(current.expiration_time, now) => Ok(()),
            current => Err(current.ok()),
        }
    };
    if still_expired().await.is_err() {
        return Ok(Expiry::Renewed);
    }
    let mut panel = load_panel(ctx, account.panel_code).await?;
    if let Some(panel) = &mut panel
        && !switch_off_for_expiry(ctx, panel, account).await
    {
        return Ok(Expiry::Failed);
    }
    let Err(current) = still_expired().await else {
        update_status(ctx, account.code, "expired").await;
        return Ok(Expiry::Expired);
    };
    // Extended while its admin was being switched off, so the admin is needed again.
    if let Some(current) = current.filter(|current| current.status == "active")
        && let Some(panel) = &mut panel
        && let Err(err) = activate_reseller_admin(ctx, panel, current.panel_admin_id).await
    {
        tracing::error!(
            "renewed reseller stays switched off on the panel code={}: {err}",
            account.code
        );
        return Ok(Expiry::Failed);
    }
    Ok(Expiry::Renewed)
}

fn is_past(expiration_time: Option<i64>, moment: i64) -> bool {
    expiration_time.is_some_and(|expiration| expiration != 0 && expiration <= moment)
}

/// `None`: the account was renewed or removed after the list was read.
pub(crate) async fn purge_account(
    ctx: &Ctx,
    grace_before: i64,
    account: &ResellerAccount,
) -> anyhow::Result<Option<(i64, bool)>> {
    let Ok(current) = reseller_accounts::get_account(&ctx.app.db, account.code).await else {
        return Ok(None);
    };
    if current.status != "expired" || !is_past(current.expiration_time, grace_before) {
        return Ok(None);
    }
    let (deleted_users, safe_to_drop) = purge_reseller_from_panel(ctx, &current).await?;
    if safe_to_drop {
        reseller_accounts::delete_account(&ctx.app.db, account.code).await;
    }
    Ok(Some((deleted_users, safe_to_drop)))
}

async fn expire_timed_accounts(
    ctx: &Ctx,
    now: i64,
    settings: &Settings,
    stats: &mut RunStats,
) -> anyhow::Result<()> {
    let grace_days = grace_seconds(Some(settings)) / 86_400;
    let accounts = reseller_accounts::get_accounts_to_expire(&ctx.app.db, now).await;
    for account in &accounts {
        let expired = with_reseller_account_lock(ctx, account.code, expire_account(ctx, now, account));
        match expired.await.transpose()? {
            Some(Expiry::Expired) => {}
            Some(Expiry::Failed) => {
                stats.errors += 1;
                continue;
            }
            Some(Expiry::Renewed) | None => continue,
        }
        stats.expired += 1;
        notify_user(
            ctx,
            account.telegram_id,
            &fa_with(
                "reseller_notice.expired",
                &[("username", &account.username), ("days", &grace_days)],
            ),
            NOTIFY_CONTEXT,
        )
        .await;
        send_reseller_log(
            ctx,
            ResellerLog {
                title: "admin_logs.reseller_expired",
                account: Some(account),
                event: Some(EVENT_EXPIRE),
                ..ResellerLog::default()
            },
        )
        .await?;
    }
    Ok(())
}

async fn purge_expired_accounts(
    ctx: &Ctx,
    now: i64,
    settings: &Settings,
    stats: &mut RunStats,
) -> anyhow::Result<()> {
    let grace = grace_seconds(Some(settings));
    let accounts = reseller_accounts::get_accounts_for_grace_deletion(&ctx.app.db, now - grace).await;
    for account in &accounts {
        let purged = with_reseller_account_lock(ctx, account.code, purge_account(ctx, now - grace, account));
        let Some((deleted_users, safe_to_drop)) = purged.await.transpose()?.flatten() else {
            continue;
        };
        if !safe_to_drop {
            // Keep the row so the next run retries; dropping it would orphan a live admin.
            tracing::warn!(
                "grace purge kept account={}: panel admin not removed",
                account.code
            );
            stats.errors += 1;
            continue;
        }
        stats.purged += 1;
        notify_user(
            ctx,
            account.telegram_id,
            &fa_with(
                "reseller_notice.purged",
                &[("username", &account.username), ("days", &(grace / 86_400))],
            ),
            NOTIFY_CONTEXT,
        )
        .await;
        let mut data = Map::new();
        data.insert("deleted_users".into(), Value::from(deleted_users));
        send_reseller_log(
            ctx,
            ResellerLog {
                title: "admin_logs.reseller_purged",
                account: Some(account),
                extra_lines: vec![LogText::t(
                    "admin_logs.reseller_deleted_users",
                    &[("count", &deleted_users)],
                )],
                event: Some(EVENT_PURGE),
                data: Some(data),
                ..ResellerLog::default()
            },
        )
        .await?;
    }
    Ok(())
}

async fn backfill_missing_admin_ids(ctx: &Ctx) -> anyhow::Result<()> {
    for account in reseller_accounts::get_accounts_missing_admin_id(&ctx.app.db).await {
        let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
            continue;
        };
        let admin = match find_admin_by_username(ctx, &mut panel, &account.username).await {
            Ok(admin) => admin,
            Err(err) => {
                tracing::warn!("admin id backfill failed account={}: {err}", account.code);
                continue;
            }
        };
        if let Some(admin_id) = admin.and_then(|admin| admin.id).filter(|id| *id != 0) {
            reseller_accounts::update_account(
                &ctx.app.db,
                account.code,
                vec![("panel_admin_id", admin_id.into())],
            )
            .await;
            tracing::info!(
                "backfilled panel_admin_id={admin_id} for reseller account={}",
                account.code
            );
        }
    }
    Ok(())
}

async fn purge_old_billing_snapshots(ctx: &Ctx, now: i64, stats: &mut RunStats) -> anyhow::Result<()> {
    if now - LAST_SNAPSHOT_CLEANUP_AT.load(Ordering::Relaxed) < 3600 {
        return Ok(());
    }
    let cutoff = now - BILLING_SNAPSHOT_RETENTION_DAYS * 86_400;
    let removed = snapshots::delete_snapshots_before(&ctx.app.db, cutoff).await;
    backfill_missing_admin_ids(ctx).await?;
    let events_cutoff = now - EVENT_RETENTION_DAYS * 86_400;
    reseller_events::delete_events_before(&ctx.app.db, events_cutoff).await;
    LAST_SNAPSHOT_CLEANUP_AT.store(now, Ordering::Relaxed);
    if removed > 0 {
        stats.snapshots_purged = removed;
        tracing::info!(
            "Purged {removed} reseller billing snapshots older than {BILLING_SNAPSHOT_RETENTION_DAYS} days"
        );
    }
    Ok(())
}

pub async fn run_reseller_billing(ctx: &Ctx) -> anyhow::Result<()> {
    let started = Instant::now();
    tracing::debug!("[JOB] reseller_billing started");

    let settings = settings::get_settings(&ctx.app.db).await;
    let Some(settings) = settings.filter(|settings| settings.flag("reseller_sale_mode")) else {
        tracing::debug!("[JOB] reseller_billing skipped (reseller_sale_mode off)");
        return Ok(());
    };

    let mut stats = RunStats::default();
    let now = now_secs();
    purge_old_billing_snapshots(ctx, now, &mut stats).await?;
    expire_timed_accounts(ctx, now, &settings, &mut stats).await?;
    purge_expired_accounts(ctx, now, &settings, &mut stats).await?;
    try_reactivate_suspended(ctx, &mut stats).await?;

    let hourly_accounts = reseller_accounts::get_billable_accounts(&ctx.app.db, &["hourly"]).await;
    stats.hourly_accounts = hourly_accounts.len();
    let mut hourly_panels = panels_by_code(ctx).await?;
    let hourly_plans = load_plans(ctx, &hourly_accounts).await;
    for account in &hourly_accounts {
        if account.status == "suspended" {
            continue;
        }
        let plan = resolve_plan(ctx, account, Some(&hourly_plans)).await;
        let panel = hourly_panels.get_mut(&account.panel_code);
        if let Err(err) = process_hourly_account(ctx, account, now, &mut stats, panel, plan).await {
            stats.errors += 1;
            tracing::error!("hourly billing error code={}: {err}", account.code);
        }
    }

    let usage_accounts = reseller_accounts::get_billable_accounts(&ctx.app.db, &["usage"]).await;
    stats.usage_accounts = usage_accounts.len();
    for (panel_code, panel_accounts) in group_by_panel(usage_accounts) {
        let Some(mut panel) = load_panel(ctx, panel_code).await? else {
            continue;
        };
        let admin_ids = panel_accounts.iter().map(|account| account.panel_admin_id);
        let admins_by_id = match get_reseller_admins_by_id(ctx, &mut panel, admin_ids).await {
            Ok(admins) => admins,
            Err(err) => {
                stats.errors += panel_accounts.len() as u64;
                tracing::error!("usage billing admins fetch error panel={panel_code}: {err}");
                continue;
            }
        };
        for account in panel_accounts {
            let code = account.code;
            let admin = account.panel_admin_id.and_then(|id| admins_by_id.get(&id));
            if let Err(err) =
                process_usage_account(ctx, account, &settings, now, &mut stats, &mut panel, admin).await
            {
                stats.errors += 1;
                tracing::error!("usage billing error code={code}: {err}");
            }
        }
    }

    let elapsed = started.elapsed().as_secs_f64();
    tracing::info!(
        "[JOB] reseller_billing | duration={elapsed:.2}s, hourly={}, usage={}, \
         hourly_charged={}, usage_charged={}, suspended={}, reactivated={}, \
         expired={}, purged={}, snapshots_purged={}, errors={}",
        stats.hourly_accounts,
        stats.usage_accounts,
        stats.hourly_charged,
        stats.usage_charged,
        stats.suspended,
        stats.reactivated,
        stats.expired,
        stats.purged,
        stats.snapshots_purged,
        stats.errors
    );
    Ok(())
}
