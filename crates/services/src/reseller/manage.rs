use std::collections::BTreeSet;

use pgb_core::i18n::{fa, fa_with};
use pgb_domain::crypto::{decrypt_data, encrypt_data};
use pgb_domain::db::SqlValue;
use pgb_domain::format::time_date;
use pgb_domain::models::{Panels, ResellerAccount, ResellerPlan};
use pgb_domain::pyfmt::{fmt_int_commas, py_strip};
use pgb_domain::repo::{
    reseller_accounts, reseller_billing_snapshots, reseller_plans, secrets, settings, user as user_repo,
};
use pgb_panel::models::AdminModify;
use serde_json::{Map, Value};

use super::logging::{
    ActorRole, EVENT_DELETE, EVENT_PASSWORD, EVENT_PAUSE, EVENT_RESUME, ResellerLog, send_reseller_log,
};
use super::panel_sync::purge_reseller_from_panel;
use super::plan_rules::{
    ADDON_DAYS, ADDON_USERS, ADDON_VOLUME, PAYG_MODES, addon_price, is_renewable,
    panel_reseller_button_enabled, rule_for,
};
use super::pricing::resolve_live_unit_price;
use super::usage_cap::USAGE_CAPPED_STATUS;
use super::usage_meter::pending_usage_charge;
use crate::billing::renewal::save_with_retry;
use crate::billing::reseller_purchase::{generate_admin_password, panel_login_url};
use crate::panels::admins::{
    activate_reseller_admin, get_reseller_admin, modify_reseller_admin, suspend_reseller_admin,
};
use crate::panels::{Panel, load_panel};
use crate::{Ctx, LogText};

pub const ADMIN_LOCKED_STATUS: &str = "admin_paused";

pub const ACTION_CREDENTIALS: &str = "credentials";
pub const ACTION_CHANGE_PASSWORD: &str = "change_password";
pub const ACTION_PAUSE: &str = "pause";
pub const ACTION_RESUME: &str = "resume";
pub const ACTION_RENEW: &str = "renew";
pub const ACTION_USAGE_REPORT: &str = "usage_report";
pub const ACTION_USAGE_CAP: &str = "usage_cap";
pub const ACTION_BUY_CAPACITY: &str = "buy_user_capacity";
pub const ACTION_EXTRA_DAYS: &str = "extra_days";
pub const ACTION_EXTRA_VOLUME: &str = "extra_volume";
pub const ACTION_DELETE: &str = "delete";

pub fn is_admin_locked(account: &ResellerAccount) -> bool {
    account.status == ADMIN_LOCKED_STATUS
}

pub fn account_actions(
    account: &ResellerAccount,
    panel: Option<&Panels>,
    plan: Option<&ResellerPlan>,
) -> BTreeSet<&'static str> {
    let enabled = |key: &str| panel.is_none_or(|panel| panel_reseller_button_enabled(panel, key));
    let mut actions = BTreeSet::new();
    if !is_admin_locked(account) {
        if enabled("credentials") {
            actions.insert(ACTION_CREDENTIALS);
        }
        if enabled("change_password") {
            actions.insert(ACTION_CHANGE_PASSWORD);
        }
        if enabled("toggle_status") {
            if account.status == "paused" {
                actions.insert(ACTION_RESUME);
            } else if matches!(account.status.as_str(), "active" | "suspended") {
                actions.insert(ACTION_PAUSE);
            }
        }
        if is_renewable(&account.pricing_mode) && account.plan_id.is_some_and(|id| id != 0) && plan.is_some()
        {
            actions.insert(ACTION_RENEW);
        }
        if PAYG_MODES.contains(&account.pricing_mode.as_str()) && enabled("usage_report") {
            actions.insert(ACTION_USAGE_REPORT);
        }
        if rule_for(Some(&account.pricing_mode)).usage_cap && enabled("usage_cap") {
            actions.insert(ACTION_USAGE_CAP);
        }
        if addon_price(plan, ADDON_DAYS) != 0
            && account.expiration_time.is_some_and(|t| t != 0)
            && enabled(ACTION_EXTRA_DAYS)
        {
            actions.insert(ACTION_EXTRA_DAYS);
        }
        if addon_price(plan, ADDON_VOLUME) != 0
            && account.data_limit.unwrap_or(0) > 0
            && account.status != "expired"
            && enabled(ACTION_EXTRA_VOLUME)
        {
            actions.insert(ACTION_EXTRA_VOLUME);
        }
        if addon_price(plan, ADDON_USERS) != 0
            && account.max_users.unwrap_or(0) > 0
            && enabled(ACTION_BUY_CAPACITY)
        {
            actions.insert(ACTION_BUY_CAPACITY);
        }
    }
    if enabled("delete") {
        actions.insert(ACTION_DELETE);
    }
    actions
}

pub async fn get_owned_account(ctx: &Ctx, code: i64, telegram_id: i64) -> Option<ResellerAccount> {
    reseller_accounts::get_account(&ctx.app.db, code)
        .await
        .ok()
        .filter(|account| account.telegram_id == telegram_id)
}

pub async fn account_plan(ctx: &Ctx, account: &ResellerAccount) -> Option<ResellerPlan> {
    match account.plan_id.filter(|id| *id != 0) {
        Some(plan_id) => reseller_plans::get_plan(&ctx.app.db, plan_id).await,
        None => None,
    }
}

#[derive(Debug, Clone)]
pub struct AccountLiveInfo {
    pub login_url: String,
    pub used_traffic: i64,
    pub data_limit: i64,
    pub total_users: i64,
    pub live_rate: f64,
    pub balance: Option<i64>,
    pub billed_total: Option<i64>,
    pub grace_days_left: Option<i64>,
}

pub async fn load_account_live_info(ctx: &Ctx, account: &ResellerAccount) -> anyhow::Result<AccountLiveInfo> {
    let db = &ctx.app.db;
    let mut panel = load_panel(ctx, account.panel_code).await?;
    let plan = account_plan(ctx, account).await;
    let admin = match panel.as_mut() {
        Some(panel) => get_reseller_admin(ctx, panel, account.panel_admin_id).await?,
        None => None,
    };
    let account_limit = account.data_limit.unwrap_or(0);
    let used_traffic = admin.as_ref().and_then(|a| a.used_traffic).unwrap_or(0);
    let data_limit = match &admin {
        Some(admin) => admin
            .data_limit
            .filter(|limit| *limit != 0)
            .unwrap_or(account_limit),
        None => account_limit,
    };

    let mut grace_days_left = None;
    if let Some(expiration) = account.expiration_time.filter(|t| *t != 0)
        && account.status == "expired"
    {
        let grace = super::accounts::grace_seconds(settings::get_settings(db).await.as_deref());
        let grace_left = (expiration + grace - time_date(None)?.stamp).max(0);
        grace_days_left = Some(if grace_left != 0 {
            (grace_left / 86400).max(1)
        } else {
            0
        });
    }

    let (mut balance, mut billed_total) = (None, None);
    if PAYG_MODES.contains(&account.pricing_mode.as_str()) {
        balance = match user_repo::read_user(db, account.telegram_id).await? {
            Some(user) => user.amount,
            None => Some(0),
        };
        let state = reseller_accounts::load_billing_state(account.billing_state.as_deref());
        let state_total = match state.get("total_billed") {
            Some(value) if pgb_domain::db::json_truthy(value) => super::json_to_int(value)?,
            _ => 0,
        };
        let (_, snapshot_total) = reseller_billing_snapshots::get_usage_totals(db, account.code).await;
        billed_total = Some(state_total.max(snapshot_total));
    }

    Ok(AccountLiveInfo {
        login_url: panel.as_ref().map_or_else(|| "—".to_string(), panel_login_url),
        used_traffic,
        data_limit,
        total_users: admin.as_ref().and_then(|a| a.total_users).unwrap_or(0),
        live_rate: resolve_live_unit_price(plan.as_ref()),
        balance,
        billed_total,
        grace_days_left,
    })
}

pub fn reveal_password(account: &ResellerAccount) -> anyhow::Result<String> {
    let key = secrets::get_crypto_key()?;
    Ok(decrypt_data(&account.password_encrypted, &key)?)
}

pub(super) async fn save_account(ctx: &Ctx, code: i64, action: &str, values: Vec<(&str, SqlValue)>) -> bool {
    let saved =
        save_with_retry(|| reseller_accounts::update_account(&ctx.app.db, code, values.clone())).await;
    if !saved {
        log_unsaved(code, action, &values);
    }
    saved
}

pub(super) async fn save_resumed_account(
    ctx: &Ctx,
    code: i64,
    action: &str,
    values: Vec<(&str, SqlValue)>,
) -> bool {
    let saved =
        save_with_retry(|| reseller_accounts::reset_billing_clock(&ctx.app.db, code, None, values.clone()))
            .await;
    if !saved {
        log_unsaved(code, action, &values);
    }
    saved
}

fn log_unsaved(code: i64, action: &str, values: &[(&str, SqlValue)]) {
    tracing::error!("{action} of reseller account {code} was not saved: {values:?}");
}

pub(super) async fn drop_account(ctx: &Ctx, code: i64) -> bool {
    let db = &ctx.app.db;
    let dropped = save_with_retry(|| async {
        reseller_accounts::delete_account(db, code).await
            || matches!(reseller_accounts::get_account(db, code).await, Err(message) if message == "Account not found.")
    })
    .await;
    if !dropped {
        tracing::error!("Reseller account {code} is gone from the panel but its row was not deleted");
    }
    dropped
}

pub async fn reset_password(
    ctx: &Ctx,
    account: &ResellerAccount,
    actor_id: Option<i64>,
) -> anyhow::Result<(bool, String, Option<String>)> {
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return Ok((false, fa("manage_user.panel_not_found").into(), None));
    };
    let key = secrets::get_crypto_key()?;
    let password = generate_admin_password(16, Some(&account.username));
    let change = AdminModify {
        password: Some(password.clone()),
        ..AdminModify::default()
    };
    if let Err(err) = modify_reseller_admin(ctx, &mut panel, account.panel_admin_id, change).await {
        tracing::error!("password reset failed code={}: {err}", account.code);
        return Ok((false, fa("reseller_account.password_failed").into(), None));
    }
    // The panel already has the new password; its encrypted value stays out of the log.
    let encrypted = encrypt_data(&password, &key);
    let saved = save_with_retry(|| {
        reseller_accounts::update_account(
            &ctx.app.db,
            account.code,
            vec![("password_encrypted", encrypted.clone().into())],
        )
    })
    .await;
    if !saved {
        tracing::error!(
            "The new password of reseller account {} is set on the panel but was not saved",
            account.code
        );
        return Ok((false, fa("reseller_account.password_failed").into(), None));
    }
    send_reseller_log(
        ctx,
        ResellerLog {
            title: "admin_logs.reseller_password",
            account: Some(account),
            actor_id,
            event: Some(EVENT_PASSWORD),
            ..ResellerLog::default()
        },
    )
    .await?;
    Ok((true, fa("manage_user.password_changed").into(), Some(password)))
}

async fn resume_balance_error(
    ctx: &Ctx,
    account: &ResellerAccount,
    panel: &mut Panel,
) -> anyhow::Result<Option<String>> {
    if !PAYG_MODES.contains(&account.pricing_mode.as_str()) {
        return Ok(None);
    }
    let Some(user) = user_repo::read_user(&ctx.app.db, account.telegram_id).await? else {
        return Ok(None);
    };
    let amount = user.amount.unwrap_or(0);
    let plan = account_plan(ctx, account).await;
    if account.pricing_mode == "usage" {
        let pending = pending_usage_charge(ctx, account, panel, plan.as_ref()).await?;
        let needed = 1.max(pending.unwrap_or(0));
        if amount < needed {
            return Ok(Some(fa_with(
                "reseller_account.wallet_too_low",
                &[("amount", &fmt_int_commas(needed))],
            )));
        }
    }
    if account.pricing_mode == "hourly" {
        let rate = resolve_live_unit_price(plan.as_ref()).trunc() as i64;
        if amount < 1.max(rate.div_euclid(60)) {
            return Ok(Some(fa("reseller_account.hourly_wallet_low").into()));
        }
    }
    Ok(None)
}

pub async fn pause_account(ctx: &Ctx, account: &ResellerAccount) -> anyhow::Result<(bool, String)> {
    if is_admin_locked(account) {
        return Ok((false, fa("api_resellers.paused_by_admin").into()));
    }
    match account.status.as_str() {
        "paused" => return Ok((true, fa("reseller_account.already_paused").into())),
        "expired" => return Ok((false, fa("reseller_account.expired").into())),
        USAGE_CAPPED_STATUS => {
            return Ok((false, fa("reseller_account.usage_capped").into()));
        }
        _ => {}
    }
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return Ok((false, fa("manage_user.panel_not_found").into()));
    };
    if let Err(err) = suspend_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
        tracing::error!("pause reseller failed code={}: {err}", account.code);
        return Ok((false, fa("reseller_account.pause_failed").into()));
    }
    if !save_account(ctx, account.code, "Pause", vec![("status", "paused".into())]).await {
        return Ok((false, fa("reseller_account.pause_failed").into()));
    }
    send_reseller_log(
        ctx,
        ResellerLog {
            title: "admin_logs.reseller_paused_by_user",
            account: Some(account),
            actor_id: Some(account.telegram_id),
            event: Some(EVENT_PAUSE),
            ..ResellerLog::default()
        },
    )
    .await?;
    Ok((true, fa("reseller_account.paused").into()))
}

pub async fn resume_account(ctx: &Ctx, account: &ResellerAccount) -> anyhow::Result<(bool, String)> {
    if is_admin_locked(account) {
        return Ok((false, fa("reseller_account.resume_admin_only").into()));
    }
    if account.status != "paused" {
        return Ok((false, fa("reseller_account.not_paused").into()));
    }
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return Ok((false, fa("manage_user.panel_not_found").into()));
    };
    if let Some(error) = resume_balance_error(ctx, account, &mut panel).await? {
        return Ok((false, error));
    }
    if let Err(err) = activate_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
        tracing::error!("resume reseller failed code={}: {err}", account.code);
        return Ok((false, fa("reseller_account.resume_failed").into()));
    }
    if !save_resumed_account(ctx, account.code, "Resume", vec![("status", "active".into())]).await {
        return Ok((false, fa("reseller_account.resume_failed").into()));
    }
    send_reseller_log(
        ctx,
        ResellerLog {
            title: "admin_logs.reseller_resumed_by_user",
            account: Some(account),
            actor_id: Some(account.telegram_id),
            event: Some(EVENT_RESUME),
            ..ResellerLog::default()
        },
    )
    .await?;
    Ok((true, fa("reseller_account.resumed").into()))
}

pub fn delete_confirmation_matches(account: &ResellerAccount, typed: &str) -> bool {
    let expected = py_strip(&account.username);
    !expected.is_empty() && py_strip(typed).to_lowercase() == expected.to_lowercase()
}

pub async fn delete_account(
    ctx: &Ctx,
    account: &ResellerAccount,
    actor_id: Option<i64>,
) -> anyhow::Result<(bool, String)> {
    let (deleted_users, safe_to_drop) = purge_reseller_from_panel(ctx, account).await?;
    if !safe_to_drop {
        return Ok((false, fa("reseller_account.delete_failed").into()));
    }
    if !drop_account(ctx, account.code).await {
        return Ok((false, fa("reseller_account.delete_failed").into()));
    }
    let mut data = Map::new();
    data.insert("deleted_users".into(), Value::from(deleted_users));
    send_reseller_log(
        ctx,
        ResellerLog {
            title: "admin_logs.reseller_deleted",
            account: Some(account),
            actor_id: Some(actor_id.filter(|id| *id != 0).unwrap_or(account.telegram_id)),
            actor_role: Some(ActorRole::User),
            extra_lines: vec![LogText::t(
                "admin_logs.reseller_deleted_users",
                &[("count", &deleted_users)],
            )],
            event: Some(EVENT_DELETE),
            data: Some(data),
            ..ResellerLog::default()
        },
    )
    .await?;
    Ok((
        true,
        fa_with(
            "reseller_account.deleted",
            &[("username", &account.username), ("count", &deleted_users)],
        ),
    ))
}
