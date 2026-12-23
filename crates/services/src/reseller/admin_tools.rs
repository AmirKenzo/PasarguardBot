use pgb_core::i18n::{fa, fa_with};
use pgb_core::time::now_secs;
use pgb_domain::crypto::encrypt_data;
use pgb_domain::db::SqlValue;
use pgb_domain::format::conversions::gigabytes_to_bytes;
use pgb_domain::format::{PyNum, format_size};
use pgb_domain::models::{ResellerAccount, ResellerPlan};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_domain::repo::{reseller_accounts, reseller_plans, secrets, user as user_repo};
use pgb_panel::models::{AdminModify, RoleLimits};
use serde_json::{Map, Value, json};

use super::logging::{
    ActorRole, EVENT_ADMIN_PAUSE, EVENT_ADMIN_RESUME, EVENT_DATA_LIMIT, EVENT_DELETE, EVENT_EXTEND,
    EVENT_MAX_USERS, EVENT_PANEL_SYNC, EVENT_PASSWORD, EVENT_PLAN_CHANGE, EVENT_RENEW, EVENT_USAGE_CAP_SET,
    EVENT_USAGE_FORGIVEN, ResellerLog, limit_line, new_cap_line, send_reseller_log, size_line,
};
use super::manage::{account_plan, drop_account, save_account, save_resumed_account};
use super::panel_sync::purge_reseller_from_panel;
use super::plan_rules::{Need, PAYG_MODES, USAGE, is_renewable, rule_for};
use super::pricing::resolve_live_unit_price;
use super::usage_cap::USAGE_CAPPED_STATUS;
use super::usage_meter::pending_usage_charge;
use crate::billing::refund::give_back;
use crate::billing::renewal::save_with_retry;
use crate::billing::reseller_purchase::generate_admin_password;
use crate::panels::admins::{
    activate_reseller_admin, get_reseller_admin, modify_reseller_admin, set_reseller_admin_limit,
    suspend_reseller_admin,
};
use crate::panels::{Panel, load_panel};
use crate::users::locks::with_reseller_account_lock;
use crate::{Ctx, LogText};

pub const ADMIN_LOCKED_STATUS: &str = "admin_paused";
const DISABLED_STATUSES: [&str; 5] = ["paused", "suspended", "expired", "admin_paused", "usage_capped"];

pub type Outcome = anyhow::Result<(bool, String)>;

fn done(ok: bool, message: impl Into<String>) -> Outcome {
    Ok((ok, message.into()))
}

fn size(bytes: i64) -> String {
    format_size(Some(PyNum::Int(bytes)), 0)
}

fn data(value: Value) -> Option<Map<String, Value>> {
    match value {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

async fn admin_log(
    ctx: &Ctx,
    title: &str,
    account: &ResellerAccount,
    actor_id: i64,
    extra_lines: Vec<LogText>,
    event: &str,
    details: Option<Map<String, Value>>,
) -> anyhow::Result<()> {
    send_reseller_log(
        ctx,
        ResellerLog {
            title,
            account: Some(account),
            actor_id: Some(actor_id),
            actor_role: Some(ActorRole::Admin),
            extra_lines,
            event: Some(event),
            data: details,
            ..ResellerLog::default()
        },
    )
    .await
}

pub async fn reset_password_by_admin(
    ctx: &Ctx,
    account: &ResellerAccount,
    actor_id: i64,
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
    admin_log(
        ctx,
        "admin_logs.reseller_password_by_admin",
        account,
        actor_id,
        Vec::new(),
        EVENT_PASSWORD,
        None,
    )
    .await?;
    Ok((true, fa("manage_user.password_changed").into(), Some(password)))
}

async fn resume_balance_error(ctx: &Ctx, account: &ResellerAccount) -> anyhow::Result<Option<String>> {
    if !PAYG_MODES.contains(&account.pricing_mode.as_str()) {
        return Ok(None);
    }
    let Some(user) = user_repo::read_user(&ctx.app.db, account.telegram_id).await? else {
        return Ok(None);
    };
    let amount = user.amount.unwrap_or(0);
    if account.pricing_mode == "usage" {
        let mut needed = 1;
        if let Some(mut panel) = load_panel(ctx, account.panel_code).await? {
            let plan = account_plan(ctx, account).await;
            let pending = pending_usage_charge(ctx, account, &mut panel, plan.as_ref()).await?;
            needed = needed.max(pending.unwrap_or(0));
        }
        if amount < needed {
            return Ok(Some(fa_with(
                "reseller_account.user_wallet_too_low",
                &[("amount", &fmt_int_commas(needed))],
            )));
        }
    }
    if account.pricing_mode == "hourly" {
        let plan = account_plan(ctx, account).await;
        let rate = resolve_live_unit_price(plan.as_ref()).trunc() as i64;
        if amount < (rate.div_euclid(60)).max(1) {
            return Ok(Some(fa("reseller_account.user_hourly_wallet_low").into()));
        }
    }
    Ok(None)
}

pub async fn pause_account_by_admin(ctx: &Ctx, account: &ResellerAccount, actor_id: i64) -> Outcome {
    if account.status == ADMIN_LOCKED_STATUS {
        return done(true, fa("reseller_account.already_locked"));
    }
    if account.status == "expired" {
        return done(false, fa("reseller_account.expired"));
    }
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return done(false, fa("manage_user.panel_not_found"));
    };
    if let Err(err) = suspend_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
        tracing::error!("admin pause reseller failed code={}: {err}", account.code);
        return done(false, fa("reseller_account.pause_failed"));
    }
    let values = vec![("status", ADMIN_LOCKED_STATUS.into())];
    if !save_account(ctx, account.code, "Admin pause", values).await {
        return done(false, fa("reseller_account.pause_failed"));
    }
    admin_log(
        ctx,
        "admin_logs.reseller_paused_by_admin",
        account,
        actor_id,
        Vec::new(),
        EVENT_ADMIN_PAUSE,
        None,
    )
    .await?;
    done(true, fa("reseller_account.paused_by_admin"))
}

pub async fn resume_account_by_admin(ctx: &Ctx, account: &ResellerAccount, actor_id: i64) -> Outcome {
    if account.status != "paused" && account.status != ADMIN_LOCKED_STATUS {
        return done(false, fa("reseller_account.not_paused"));
    }
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return done(false, fa("manage_user.panel_not_found"));
    };
    if account.status == "paused"
        && let Some(error) = resume_balance_error(ctx, account).await?
    {
        return done(false, error);
    }
    if let Err(err) = activate_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
        tracing::error!("admin resume reseller failed code={}: {err}", account.code);
        return done(false, fa("reseller_account.resume_failed"));
    }
    let values = vec![("status", "active".into())];
    if !save_resumed_account(ctx, account.code, "Admin resume", values).await {
        return done(false, fa("reseller_account.resume_failed"));
    }
    admin_log(
        ctx,
        "admin_logs.reseller_resumed_by_admin",
        account,
        actor_id,
        Vec::new(),
        EVENT_ADMIN_RESUME,
        None,
    )
    .await?;
    done(true, fa("reseller_account.resumed_by_admin"))
}

pub async fn extend_account_by_admin(
    ctx: &Ctx,
    account: &ResellerAccount,
    days: i64,
    actor_id: i64,
) -> Outcome {
    if days <= 0 {
        return done(false, fa("reseller_account.bad_days"));
    }
    let Some(expiration) = account.expiration_time.filter(|v| *v != 0) else {
        return done(false, fa("manage_user.reseller_no_expiry"));
    };
    let new_expiry = expiration.max(now_secs()) + days * 86400;
    let reactivated = account.status == "expired";
    if reactivated {
        let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
            return done(false, fa("manage_user.panel_not_found"));
        };
        if let Err(err) = activate_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
            tracing::error!("admin extend reactivate failed code={}: {err}", account.code);
            return done(false, fa("reseller_account.resume_failed"));
        }
        let values = vec![
            ("status", "active".into()),
            ("expiration_time", new_expiry.into()),
        ];
        if !save_resumed_account(ctx, account.code, "Admin extension", values).await {
            return done(false, fa("reseller_account.resume_failed"));
        }
    } else {
        let values = vec![("expiration_time", new_expiry.into())];
        if !save_account(ctx, account.code, "Admin extension", values).await {
            anyhow::bail!("the extension of account {} was not saved", account.code);
        }
    }
    admin_log(
        ctx,
        "admin_logs.reseller_extended",
        account,
        actor_id,
        vec![LogText::t("admin_logs.reseller_added_days", &[("days", &days)])],
        EVENT_EXTEND,
        data(json!({ "days": days, "expiration_time": new_expiry, "reactivated": reactivated })),
    )
    .await?;
    let mut message = fa_with("reseller_account.extended", &[("days", &days)]);
    if reactivated {
        message.push_str(fa("reseller_account.resumed_suffix"));
    }
    done(true, message)
}

async fn write_max_users(
    ctx: &Ctx,
    panel: &mut Panel,
    account: &ResellerAccount,
    limit: i64,
) -> anyhow::Result<()> {
    let Some(current) = get_reseller_admin(ctx, panel, account.panel_admin_id).await? else {
        anyhow::bail!("admin not found on panel");
    };
    let mut overrides: RoleLimits = current.permission_overrides.unwrap_or_default();
    overrides.max_users = (limit > 0).then_some(limit);
    let change = AdminModify {
        permission_overrides: Some(overrides),
        ..AdminModify::default()
    };
    modify_reseller_admin(ctx, panel, account.panel_admin_id, change).await?;
    Ok(())
}

async fn sync_reseller_max_users(
    ctx: &Ctx,
    account: &ResellerAccount,
    max_users: i64,
) -> anyhow::Result<Option<String>> {
    if account.max_users.unwrap_or(0) == max_users {
        return Ok(None);
    }
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return Ok(Some(fa("reseller_account.panel_missing").into()));
    };
    match get_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
        Ok(None) => return Ok(Some(fa("reseller_account.admin_missing").into())),
        Ok(Some(_)) => {}
        Err(err) => {
            tracing::error!("web max_users sync failed code={}: {err}", account.code);
            return Ok(Some(fa("reseller_account.max_users_failed").into()));
        }
    }
    if let Err(err) = write_max_users(ctx, &mut panel, account, max_users).await {
        tracing::error!("web max_users sync failed code={}: {err}", account.code);
        return Ok(Some(fa("reseller_account.max_users_failed").into()));
    }
    Ok(None)
}

pub async fn set_max_users_by_admin(
    ctx: &Ctx,
    account: &ResellerAccount,
    max_users: i64,
    actor_id: i64,
) -> Outcome {
    if max_users < 0 {
        return done(false, fa("reseller_account.bad_value"));
    }
    let before = account.max_users.unwrap_or(0);
    if before == max_users {
        return done(true, fa("reseller_account.max_users_unchanged"));
    }
    if let Some(error) = sync_reseller_max_users(ctx, account, max_users).await? {
        return done(false, error);
    }
    let plan_max = account_plan(ctx, account).await.map_or(0, |plan| plan.max_users);
    let extra = if max_users != 0 && plan_max != 0 {
        (max_users - plan_max).max(0)
    } else {
        0
    };
    let saved = save_account(
        ctx,
        account.code,
        "User limit",
        vec![
            ("max_users", (max_users != 0).then_some(max_users).into()),
            ("extra_users", (extra != 0).then_some(extra).into()),
        ],
    )
    .await;
    if !saved {
        return done(false, fa("reseller_account.max_users_failed"));
    }
    admin_log(
        ctx,
        "admin_logs.reseller_max_users_changed",
        account,
        actor_id,
        vec![
            LogText::t("admin_logs.reseller_count_before", &[("before", &before)]),
            LogText::t("admin_logs.reseller_count_after", &[("after", &max_users)]),
        ],
        EVENT_MAX_USERS,
        data(json!({ "limit_before": before, "limit_after": max_users })),
    )
    .await?;
    done(
        true,
        if max_users != 0 {
            fa("reseller_account.max_users_changed")
        } else {
            fa("reseller_account.max_users_removed")
        },
    )
}

pub async fn delete_account_by_admin(ctx: &Ctx, account: &ResellerAccount, actor_id: i64) -> Outcome {
    let (deleted_users, safe_to_drop) = purge_reseller_from_panel(ctx, account).await?;
    if !safe_to_drop {
        return done(false, fa("reseller_account.delete_failed"));
    }
    if !drop_account(ctx, account.code).await {
        return done(false, fa("reseller_account.delete_failed"));
    }
    admin_log(
        ctx,
        "admin_logs.reseller_deleted",
        account,
        actor_id,
        vec![LogText::t(
            "admin_logs.reseller_deleted_users",
            &[("count", &deleted_users)],
        )],
        EVENT_DELETE,
        data(json!({ "deleted_users": deleted_users })),
    )
    .await?;
    done(
        true,
        fa_with(
            "reseller_account.deleted",
            &[("username", &account.username), ("count", &deleted_users)],
        ),
    )
}

pub async fn set_reseller_usage_cap_by_admin(
    ctx: &Ctx,
    account: &ResellerAccount,
    gigabytes: Option<f64>,
    actor_id: i64,
) -> Outcome {
    if account.pricing_mode != "usage" {
        return done(false, fa("reseller_account.cap_usage_plan_only"));
    }
    if gigabytes.is_some_and(|gb| gb < 0.0) {
        return done(false, fa("reseller_account.bad_value"));
    }
    let cap_bytes = gigabytes.filter(|gb| *gb > 0.0).map(gigabytes_to_bytes);
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return done(false, fa("manage_user.panel_not_found"));
    };
    let used = get_reseller_admin(ctx, &mut panel, account.panel_admin_id)
        .await?
        .and_then(|admin| admin.used_traffic)
        .unwrap_or(0);

    let mut updates: Vec<(&str, SqlValue)> = vec![("usage_cap_bytes", cap_bytes.into())];
    let mut new_status: Option<&str> = None;
    let (mut reactivated, mut capped_now) = (false, false);
    if account.status == USAGE_CAPPED_STATUS {
        if cap_bytes.is_none_or(|cap| used < cap) {
            if let Err(err) = activate_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
                tracing::error!("usage-cap reactivate failed code={}: {err}", account.code);
                return done(false, fa("reseller_account.reactivate_failed"));
            }
            new_status = Some("active");
            reactivated = true;
        }
    } else if account.status == "active"
        && let Some(cap) = cap_bytes
        && used >= cap
    {
        if let Err(err) = suspend_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
            tracing::error!("usage-cap immediate suspend failed code={}: {err}", account.code);
            return done(false, fa("reseller_account.cap_failed"));
        }
        new_status = Some(USAGE_CAPPED_STATUS);
        capped_now = true;
    }
    if let Some(status) = new_status {
        updates.push(("status", status.into()));
    }
    if !save_account(ctx, account.code, "Usage cap", updates).await {
        return done(
            false,
            if reactivated {
                fa("reseller_account.reactivate_failed")
            } else {
                fa("reseller_account.cap_failed")
            },
        );
    }
    let mut account = account.clone();
    account.usage_cap_bytes = cap_bytes;
    if let Some(status) = new_status {
        account.status = status.to_string();
    }

    let (message, title) = match cap_bytes {
        None => {
            let mut message = fa("reseller_account.cap_removed").to_string();
            if reactivated {
                message.push_str(fa("reseller_account.resumed_suffix"));
            }
            (message, "admin_logs.reseller_cap_removed")
        }
        Some(cap) => {
            let mut message = fa_with("reseller_account.cap_set", &[("size", &size(cap))]);
            if capped_now {
                message.push_str(fa("reseller_account.cap_reached_suffix"));
            } else if reactivated {
                message.push_str(fa("reseller_account.resumed_suffix"));
            }
            (message, "admin_logs.reseller_cap_set")
        }
    };
    admin_log(
        ctx,
        title,
        &account,
        actor_id,
        vec![
            size_line("admin_logs.reseller_usage", used),
            new_cap_line(cap_bytes),
        ],
        EVENT_USAGE_CAP_SET,
        data(json!({
            "used_bytes": used,
            "cap_bytes": cap_bytes,
            "reactivated": reactivated,
            "capped_now": capped_now,
        })),
    )
    .await?;
    done(true, message)
}

fn effective_max_users(plan: &ResellerPlan, extra_users: Option<i64>) -> i64 {
    if plan.max_users > 0 {
        plan.max_users + extra_users.unwrap_or(0)
    } else {
        0
    }
}

fn limit_text(bytes: i64) -> String {
    if bytes != 0 {
        size(bytes)
    } else {
        fa("format.unlimited").into()
    }
}

pub async fn set_data_limit_by_admin(
    ctx: &Ctx,
    account: &ResellerAccount,
    set_gb: Option<f64>,
    add_gb: Option<f64>,
    actor_id: i64,
) -> Outcome {
    let rule = rule_for(Some(&account.pricing_mode));
    if rule.volume == Need::None {
        return done(false, fa("manage_user.volume_always_unlimited"));
    }
    let before = account.data_limit.unwrap_or(0);
    let after = if let Some(set_gb) = set_gb {
        if set_gb < 0.0 || (set_gb == 0.0 && rule.volume != Need::Optional) {
            return done(false, fa("reseller_account.volume_not_positive"));
        }
        if set_gb > 0.0 {
            gigabytes_to_bytes(set_gb)
        } else {
            0
        }
    } else if let Some(add_gb) = add_gb {
        if add_gb <= 0.0 {
            return done(false, fa("reseller_account.volume_not_positive"));
        }
        if before <= 0 {
            return done(false, fa("manage_user.volume_unlimited_now"));
        }
        before + gigabytes_to_bytes(add_gb)
    } else {
        return done(false, fa("reseller_account.no_value"));
    };

    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return done(false, fa("manage_user.panel_not_found"));
    };
    let change = AdminModify {
        data_limit: Some(after),
        ..AdminModify::default()
    };
    if let Err(err) = modify_reseller_admin(ctx, &mut panel, account.panel_admin_id, change).await {
        tracing::error!("admin data limit failed code={}: {err}", account.code);
        return done(false, fa("reseller_account.volume_failed"));
    }
    let values = vec![("data_limit", after.into())];
    if !save_account(ctx, account.code, "Data limit", values).await {
        return done(false, fa("reseller_account.volume_failed"));
    }
    admin_log(
        ctx,
        "admin_logs.reseller_volume_changed",
        account,
        actor_id,
        vec![
            limit_line("admin_logs.reseller_limit_before", before),
            limit_line("admin_logs.reseller_limit_after", after),
        ],
        EVENT_DATA_LIMIT,
        data(json!({ "before": before, "after": after })),
    )
    .await?;
    done(
        true,
        fa_with(
            "reseller_account.volume_changed",
            &[("limit", &limit_text(after))],
        ),
    )
}

pub async fn change_plan_by_admin(
    ctx: &Ctx,
    account: &ResellerAccount,
    plan_id: i64,
    actor_id: i64,
) -> Outcome {
    if plan_id == account.plan_id.unwrap_or(0) {
        return done(true, fa("reseller_account.plan_unchanged"));
    }
    let Some(plan) = reseller_plans::get_plan(&ctx.app.db, plan_id).await else {
        return done(false, fa("reseller.plan_not_found"));
    };
    if plan.panel_code != account.panel_code {
        return done(false, fa("reseller_account.plan_other_panel"));
    }
    if plan.pricing_mode != account.pricing_mode {
        return done(false, fa("reseller_account.plan_other_mode"));
    }
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return done(false, fa("manage_user.panel_not_found"));
    };
    let limit = effective_max_users(&plan, account.extra_users);
    let applied: anyhow::Result<()> = async {
        let change = AdminModify {
            role_id: Some(plan.role_id),
            ..AdminModify::default()
        };
        modify_reseller_admin(ctx, &mut panel, account.panel_admin_id, change).await?;
        write_max_users(ctx, &mut panel, account, limit).await
    }
    .await;
    if let Err(err) = applied {
        tracing::error!("admin plan change failed code={}: {err}", account.code);
        return done(false, fa("reseller_account.plan_change_failed"));
    }
    let old_plan_id = account.plan_id;
    let values = vec![
        ("plan_id", plan.id.into()),
        ("max_users", (limit != 0).then_some(limit).into()),
    ];
    if !save_account(ctx, account.code, "Plan change", values).await {
        return done(false, fa("reseller_account.plan_change_failed"));
    }
    let old_text = old_plan_id.map_or_else(|| "None".to_string(), |id| id.to_string());
    admin_log(
        ctx,
        "admin_logs.reseller_plan_changed",
        account,
        actor_id,
        vec![LogText::t(
            "admin_logs.reseller_plan_change",
            &[("old_plan", &old_text), ("new_plan", &plan.id)],
        )],
        EVENT_PLAN_CHANGE,
        data(json!({ "plan_before": old_plan_id, "plan_after": plan.id, "max_users": limit })),
    )
    .await?;
    done(true, fa("reseller_account.plan_changed"))
}

pub async fn resync_with_panel(ctx: &Ctx, account: &ResellerAccount, actor_id: i64) -> Outcome {
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return done(false, fa("manage_user.panel_not_found"));
    };
    let plan = account_plan(ctx, account).await;
    let mut change = AdminModify::default();
    let mut details = Map::new();
    details.insert("status".into(), account.status.clone().into());
    if let Some(plan) = &plan {
        change.role_id = Some(plan.role_id);
        details.insert("role_id".into(), plan.role_id.into());
    }
    let data_limit = account.data_limit.unwrap_or(0);
    if data_limit > 0 {
        change.data_limit = Some(data_limit);
        details.insert("data_limit".into(), data_limit.into());
    }
    let has_changes = change.role_id.is_some() || change.data_limit.is_some();
    let applied: anyhow::Result<()> = async {
        if has_changes {
            modify_reseller_admin(ctx, &mut panel, account.panel_admin_id, change).await?;
        }
        write_max_users(ctx, &mut panel, account, account.max_users.unwrap_or(0)).await?;
        if DISABLED_STATUSES.contains(&account.status.as_str()) {
            suspend_reseller_admin(ctx, &mut panel, account.panel_admin_id).await?;
        } else {
            activate_reseller_admin(ctx, &mut panel, account.panel_admin_id).await?;
        }
        Ok(())
    }
    .await;
    if let Err(err) = applied {
        tracing::error!("admin panel resync failed code={}: {err}", account.code);
        return done(false, fa("reseller_account.sync_failed"));
    }
    details.insert("max_users".into(), account.max_users.unwrap_or(0).into());
    admin_log(
        ctx,
        "admin_logs.reseller_synced",
        account,
        actor_id,
        Vec::new(),
        EVENT_PANEL_SYNC,
        Some(details),
    )
    .await?;
    done(true, fa("reseller_account.synced"))
}

pub async fn forgive_unbilled_usage(ctx: &Ctx, account: &ResellerAccount, actor_id: i64) -> Outcome {
    if account.pricing_mode != USAGE {
        return done(false, fa("manage_user.usage_plan_only"));
    }
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return done(false, fa("manage_user.panel_not_found"));
    };
    let Some(admin) = get_reseller_admin(ctx, &mut panel, account.panel_admin_id).await? else {
        return done(false, fa("reseller_account.admin_missing"));
    };
    let used = admin.used_traffic.unwrap_or(0);
    let forgiven = (used - account.billed_traffic.unwrap_or(0)).max(0);
    let mut updates = Map::new();
    updates.insert("last_used_traffic".into(), used.into());
    let saved = save_with_retry(|| async {
        reseller_accounts::patch_billing_state(
            &ctx.app.db,
            account.code,
            Some(&updates),
            &[],
            vec![("billed_traffic", used.into())],
        )
        .await
        .is_some()
    })
    .await;
    anyhow::ensure!(
        saved,
        "the forgiven usage of account {} was not saved (billed_traffic={used})",
        account.code
    );
    admin_log(
        ctx,
        "admin_logs.reseller_usage_forgiven",
        account,
        actor_id,
        vec![size_line("admin_logs.reseller_forgiven_size", forgiven)],
        EVENT_USAGE_FORGIVEN,
        data(json!({ "forgiven_bytes": forgiven, "billed_traffic": used })),
    )
    .await?;
    done(
        true,
        fa_with("reseller_account.usage_forgiven", &[("size", &size(forgiven))]),
    )
}

fn compute_data_limit(plan: &ResellerPlan, volume: Option<f64>) -> i64 {
    match volume {
        Some(volume) if volume > 0.0 && plan.pricing_mode == "per_tb" => gigabytes_to_bytes(volume * 1024.0),
        Some(volume) if volume > 0.0 && plan.pricing_mode == "per_gb" => gigabytes_to_bytes(volume),
        _ => plan.data_limit,
    }
}

fn purchase_price(plan: &ResellerPlan) -> i64 {
    match plan.pricing_mode.as_str() {
        "per_gb" | "per_tb" => 0,
        _ => plan.price.trunc() as i64,
    }
}

pub async fn renew_reseller_account_by_admin(
    ctx: &Ctx,
    account_code: i64,
    plan_id: i64,
    telegram_id: i64,
    actor_id: i64,
) -> Outcome {
    let renewal = renew_by_admin_locked(ctx, account_code, plan_id, telegram_id, actor_id);
    with_reseller_account_lock(ctx, account_code, renewal)
        .await
        .unwrap_or_else(|| done(false, fa("api_resellers.wallet_busy")))
}

async fn renew_by_admin_locked(
    ctx: &Ctx,
    account_code: i64,
    plan_id: i64,
    telegram_id: i64,
    actor_id: i64,
) -> Outcome {
    let db = &ctx.app.db;
    let account = match reseller_accounts::get_account(db, account_code).await {
        Ok(account) => account,
        Err(message) => return done(false, message),
    };
    if account.telegram_id != telegram_id {
        return done(false, fa("reseller_account.not_owner"));
    }
    if !is_renewable(&account.pricing_mode) {
        return done(false, fa("reseller_account.not_renewable"));
    }
    if account.plan_id.unwrap_or(0) == 0 || Some(plan_id) != account.plan_id {
        return done(false, fa("api_resellers.renew_own_plan_only"));
    }
    let Some(plan) = reseller_plans::get_plan(db, plan_id).await else {
        return done(false, fa("api_resellers.account_plan_not_found"));
    };
    if plan.pricing_mode != account.pricing_mode || plan.panel_code != account.panel_code {
        return done(false, fa("api_resellers.plan_mismatch"));
    }
    let charge = purchase_price(&plan);
    if charge <= 0 {
        return done(false, fa("api_resellers.bad_plan_price"));
    }
    let Some(user) = user_repo::read_user(db, telegram_id).await? else {
        return done(false, fa("reseller.user_not_found"));
    };
    let not_enough = fa_with(
        "reseller_account.not_enough",
        &[("amount", &fmt_int_commas(charge))],
    );
    if user.amount.unwrap_or(0) < charge {
        return done(false, not_enough);
    }
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return done(false, fa("manage_user.panel_not_found"));
    };
    let Some(current) = get_reseller_admin(ctx, &mut panel, account.panel_admin_id).await? else {
        return done(false, fa("reseller_account.admin_not_found"));
    };
    let added_bytes = compute_data_limit(&plan, account.purchased_volume);
    let current_limit = current.data_limit.unwrap_or(0);
    let used_traffic = current.used_traffic.unwrap_or(0);
    let new_limit = (added_bytes > 0).then(|| {
        (if current_limit > 0 {
            current_limit
        } else {
            used_traffic
        }) + added_bytes
    });
    let now = now_secs();
    let account_expire = if plan.duration > 0 {
        let base = account.expiration_time.filter(|v| *v != 0).unwrap_or(now);
        Some(base.max(now) + plan.duration * 86400)
    } else {
        account.expiration_time
    };

    let change = Change {
        ref_type: Some("reseller_account".into()),
        ..Change::new(Reason::ResellerRenew)
    };
    let debited = user_repo::debit_money_if_sufficient(db, telegram_id, charge, &change)
        .await
        .map_err(|err| anyhow::anyhow!("wallet debit failed: {err:?}"))?;
    if debited.is_none() {
        return done(false, not_enough);
    }

    let applied: anyhow::Result<()> = async {
        if let Some(limit) = new_limit {
            set_reseller_admin_limit(ctx, &mut panel, account.panel_admin_id, limit).await?;
        }
        let keep_locked = account.status == ADMIN_LOCKED_STATUS;
        if !keep_locked
            && let Err(err) = activate_reseller_admin(ctx, &mut panel, account.panel_admin_id).await
        {
            tracing::warn!("renew activate admin failed code={}: {err}", account.code);
        }
        let data_limit = new_limit.or(account.data_limit);
        let status = if keep_locked {
            ADMIN_LOCKED_STATUS
        } else {
            "active"
        };
        // The panel is already renewed, so a failed save is not refunded.
        let saved = save_with_retry(|| {
            reseller_accounts::update_account(
                db,
                account.code,
                vec![
                    ("plan_id", plan.id.into()),
                    ("expiration_time", account_expire.into()),
                    ("data_limit", data_limit.into()),
                    ("status", status.into()),
                ],
            )
        })
        .await;
        if !saved {
            tracing::error!(
                "Renewal of reseller account {} is paid ({charge}, user={telegram_id}) and applied on the panel but was not saved: expiration_time={account_expire:?} data_limit={data_limit:?}",
                account.code
            );
        }
        Ok(())
    }
    .await;
    if let Err(err) = applied {
        let refund_balance = give_back(ctx, telegram_id, charge, &change, None).await;
        tracing::warn!(
            "Reseller renewal rolled back balance account={} user={telegram_id} refund_balance={refund_balance:?} error={err}",
            account.code
        );
        return done(false, fa("services.renewal_refunded"));
    }

    let renewed = reseller_accounts::get_account(db, account.code)
        .await
        .unwrap_or_else(|_| account.clone());
    let mut extra = vec![LogText::t(
        "admin_logs.reseller_amount",
        &[("amount", &fmt_int_commas(charge))],
    )];
    if added_bytes > 0 {
        extra.push(size_line("admin_logs.reseller_added_volume", added_bytes));
    }
    if plan.duration != 0 {
        extra.push(LogText::t(
            "admin_logs.reseller_added_days",
            &[("days", &plan.duration)],
        ));
    }
    let logged = send_reseller_log(
        ctx,
        ResellerLog {
            title: "admin_logs.reseller_renewed",
            account: Some(&renewed),
            actor_id: Some(actor_id),
            actor_role: Some(ActorRole::Admin),
            extra_lines: extra,
            event: Some(EVENT_RENEW),
            data: data(json!({
                "amount": charge,
                "added_bytes": added_bytes,
                "added_days": plan.duration,
                "discount_code": null,
            })),
            ..ResellerLog::default()
        },
    )
    .await;
    if let Err(err) = logged {
        tracing::warn!("renewal log failed account={}: {err}", account.code);
    }
    let mut success = fa_with("reseller_account.renewed", &[("amount", &fmt_int_commas(charge))]);
    if added_bytes > 0 {
        success.push_str(&fa_with(
            "reseller_account.renewed_volume",
            &[("size", &size(added_bytes))],
        ));
    }
    if plan.duration != 0 {
        success.push_str(&fa_with(
            "reseller_account.renewed_days",
            &[("days", &plan.duration)],
        ));
    }
    done(true, success)
}
