use pgb_core::i18n::{fa, fa_with};
use pgb_domain::db::SqlValue;
use pgb_domain::format::conversions::gigabytes_to_bytes;
use pgb_domain::format::{PyNum, format_size, time_date};
use pgb_domain::models::{ResellerAccount, ResellerPlan};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_domain::repo::{reseller_accounts, user as user_repo};
use pgb_panel::models::{AdminDetails, AdminModify, RoleLimits};
use serde_json::{Map, Value};

use super::logging::{
    EVENT_CAPACITY, EVENT_EXTRA_DAYS, EVENT_EXTRA_VOLUME, ResellerLog, send_reseller_log, size_line,
};
use super::plan_rules::{ADDON_DAYS, ADDON_USERS, ADDON_VOLUME, addon_price};
use crate::billing::refund::give_back;
use crate::billing::renewal::save_with_retry;
use crate::panels::Panel;
use crate::panels::admins::{
    activate_reseller_admin, get_reseller_admin, modify_reseller_admin_confirmed, set_reseller_admin_limit,
};
use crate::users::locks::with_reseller_account_lock;
use crate::{Ctx, LogText};

pub const ADDON_MAX_QUANTITY: [(&str, i64); 3] =
    [(ADDON_DAYS, 3650), (ADDON_VOLUME, 100_000), (ADDON_USERS, 10_000)];
pub const CAPACITY_PRESETS: [i64; 6] = [5, 10, 20, 30, 50, 100];

pub fn addon_max_quantity(addon: &str) -> Option<i64> {
    ADDON_MAX_QUANTITY
        .iter()
        .find(|(key, _)| *key == addon)
        .map(|(_, max)| *max)
}

fn addon_label(addon: &str) -> &'static str {
    match addon {
        ADDON_DAYS => fa("reseller_guide.addon_days"),
        ADDON_VOLUME => fa("reseller_guide.addon_volume"),
        _ => fa("reseller_guide.addon_users"),
    }
}

fn gb_label(quantity: i64) -> String {
    format_size(Some(PyNum::Int(gigabytes_to_bytes(quantity as f64))), 0)
}

#[derive(Debug, Clone)]
pub struct AddonQuote {
    pub addon: String,
    pub quantity: i64,
    pub unit_price: i64,
    pub total: i64,
    pub before: i64,
    pub after: i64,
}

pub fn quote_addon(
    account: &ResellerAccount,
    plan: Option<&ResellerPlan>,
    addon: &str,
    quantity: i64,
) -> anyhow::Result<Result<AddonQuote, String>> {
    let Some(max_quantity) = addon_max_quantity(addon) else {
        return Ok(Err(fa("reseller_account.bad_addon").into()));
    };
    if account.status == "admin_paused" {
        return Ok(Err(fa("api_resellers.paused_by_admin").into()));
    }
    if plan.is_none() {
        return Ok(Err(fa("api_resellers.account_plan_not_found").into()));
    }
    let unit_price = addon_price(plan, addon);
    if unit_price <= 0 {
        return Ok(Err(fa_with(
            "reseller_account.addon_off",
            &[("addon", &addon_label(addon))],
        )));
    }
    if quantity <= 0 {
        return Ok(Err(fa("reseller_account.quantity_not_positive").into()));
    }
    if quantity > max_quantity {
        return Ok(Err(fa_with(
            "reseller_account.quantity_too_big",
            &[("max", &fmt_int_commas(max_quantity))],
        )));
    }

    let (before, after) = match addon {
        ADDON_DAYS => {
            let Some(expiration) = account.expiration_time.filter(|t| *t != 0) else {
                return Ok(Err(fa("manage_user.reseller_no_expiry").into()));
            };
            let now = time_date(None)?.stamp;
            (expiration, expiration.max(now) + quantity * 86400)
        }
        ADDON_VOLUME => {
            if account.status == "expired" {
                return Ok(Err(fa("reseller_account.expired_renew_first").into()));
            }
            let before = account.data_limit.unwrap_or(0);
            if before <= 0 {
                return Ok(Err(fa("reseller_account.volume_unlimited").into()));
            }
            (before, before + gigabytes_to_bytes(quantity as f64))
        }
        _ => {
            let before = account.max_users.unwrap_or(0);
            if before <= 0 {
                return Ok(Err(fa("reseller_account.users_unlimited").into()));
            }
            (before, before + quantity)
        }
    };
    Ok(Ok(AddonQuote {
        addon: addon.to_string(),
        quantity,
        unit_price,
        total: unit_price * quantity,
        before,
        after,
    }))
}

async fn apply_on_panel(
    ctx: &Ctx,
    account: &ResellerAccount,
    panel: &mut Panel,
    quote: &AddonQuote,
) -> anyhow::Result<Vec<(&'static str, SqlValue)>> {
    if quote.addon == ADDON_DAYS {
        let mut columns = vec![("expiration_time", SqlValue::from(quote.after))];
        if account.status == "expired" {
            activate_reseller_admin(ctx, panel, account.panel_admin_id).await?;
            columns.push(("status", "active".into()));
        }
        return Ok(columns);
    }
    let Some(current) = get_reseller_admin(ctx, panel, account.panel_admin_id).await? else {
        anyhow::bail!("admin not found on panel");
    };
    if quote.addon == ADDON_VOLUME {
        let panel_limit = current
            .data_limit
            .filter(|limit| *limit != 0)
            .unwrap_or(quote.before);
        let new_limit = panel_limit + (quote.after - quote.before);
        set_reseller_admin_limit(ctx, panel, account.panel_admin_id, new_limit).await?;
        return Ok(vec![("data_limit", new_limit.into())]);
    }
    let overrides = match current.permission_overrides {
        Some(mut overrides) => {
            overrides.max_users = Some(quote.after);
            overrides
        }
        None => RoleLimits::max_users(quote.after),
    };
    let change = AdminModify {
        permission_overrides: Some(overrides),
        ..AdminModify::default()
    };
    let is_applied = |admin: &AdminDetails| {
        let overrides = admin.permission_overrides.as_ref();
        overrides.and_then(|limits| limits.max_users) == Some(quote.after)
    };
    modify_reseller_admin_confirmed(ctx, panel, account.panel_admin_id, change, is_applied).await?;
    Ok(vec![
        ("max_users", quote.after.into()),
        (
            "extra_users",
            (account.extra_users.unwrap_or(0) + quote.quantity).into(),
        ),
    ])
}

pub struct AddonOrder<'a> {
    pub addon: &'a str,
    pub quantity: i64,
    pub telegram_id: i64,
    pub actor_id: Option<i64>,
    pub source: &'a str,
}

pub async fn buy_addon(
    ctx: &Ctx,
    account: &ResellerAccount,
    panel: Option<&mut Panel>,
    plan: Option<&ResellerPlan>,
    order: AddonOrder<'_>,
) -> anyhow::Result<(bool, String)> {
    with_reseller_account_lock(
        ctx,
        account.code,
        buy_addon_locked(ctx, account, panel, plan, order),
    )
    .await
    .unwrap_or_else(|| Ok((false, fa("reseller.in_progress").into())))
}

async fn buy_addon_locked(
    ctx: &Ctx,
    account: &ResellerAccount,
    panel: Option<&mut Panel>,
    plan: Option<&ResellerPlan>,
    order: AddonOrder<'_>,
) -> anyhow::Result<(bool, String)> {
    let AddonOrder {
        addon,
        quantity,
        telegram_id,
        actor_id,
        source,
    } = order;
    let db = &ctx.app.db;
    let Some(panel) = panel else {
        return Ok((false, fa("manage_user.panel_not_found").into()));
    };
    let account = match reseller_accounts::get_account(db, account.code).await {
        Ok(fresh) if fresh.telegram_id == telegram_id => fresh,
        _ => return Ok((false, fa("api_resellers.reseller_not_found").into())),
    };
    let quote = match quote_addon(&account, plan, addon, quantity)? {
        Ok(quote) => quote,
        Err(error) => return Ok((false, error)),
    };

    let change = Change {
        ref_type: Some("reseller_account".into()),
        ..Change::new(Reason::ResellerAddon)
    };
    let Some(_) = user_repo::debit_money_if_sufficient(db, telegram_id, quote.total, &change).await? else {
        return Ok((
            false,
            fa_with(
                "reseller_account.not_enough",
                &[("amount", &fmt_int_commas(quote.total))],
            ),
        ));
    };

    let applied = async {
        let columns = apply_on_panel(ctx, &account, panel, &quote).await?;
        // The panel already has the add-on, so a failed save is not refunded.
        let saved = save_with_retry(|| {
            reseller_accounts::update_account(db, account.code, columns.clone())
        })
        .await;
        if !saved {
            tracing::error!(
                "Add-on {addon} x{quantity} of reseller account {} is paid ({}, user={telegram_id}) and applied on the panel but was not saved: {columns:?}",
                account.code,
                quote.total
            );
        }
        anyhow::Ok(())
    }
    .await;
    if let Err(err) = applied {
        let refund_balance = give_back(ctx, telegram_id, quote.total, &change, None).await;
        tracing::warn!(
            "reseller addon rolled back account={} addon={addon} user={telegram_id} refund_balance={refund_balance:?} error={err}",
            account.code
        );
        return Ok((
            false,
            fa_with(
                "reseller_account.addon_refunded",
                &[("addon", &addon_label(addon))],
            ),
        ));
    }

    let (event, title, line) = match addon {
        ADDON_DAYS => (
            EVENT_EXTRA_DAYS,
            "admin_logs.reseller_days_bought",
            LogText::t("admin_logs.reseller_extra_days", &[("count", &quantity)]),
        ),
        ADDON_VOLUME => (
            EVENT_EXTRA_VOLUME,
            "admin_logs.reseller_volume_bought",
            size_line(
                "admin_logs.reseller_extra_volume",
                gigabytes_to_bytes(quantity as f64),
            ),
        ),
        _ => (
            EVENT_CAPACITY,
            "admin_logs.reseller_users_bought",
            LogText::t("admin_logs.reseller_extra_users", &[("count", &quantity)]),
        ),
    };
    let mut data = Map::new();
    data.insert("amount".into(), Value::from(quote.total));
    data.insert("quantity".into(), Value::from(quantity));
    data.insert("before".into(), Value::from(quote.before));
    data.insert("after".into(), Value::from(quote.after));
    if addon == ADDON_USERS {
        data.insert("limit_before".into(), Value::from(quote.before));
        data.insert("limit_after".into(), Value::from(quote.after));
    }
    let logged = send_reseller_log(
        ctx,
        ResellerLog {
            title,
            account: Some(&account),
            actor_id: Some(actor_id.filter(|id| *id != 0).unwrap_or(telegram_id)),
            extra_lines: vec![
                line,
                LogText::t(
                    "admin_logs.reseller_amount",
                    &[("amount", &fmt_int_commas(quote.total))],
                ),
                LogText::t("admin_logs.reseller_source", &[("source", &source)]),
            ],
            event: Some(event),
            data: Some(data),
            ..ResellerLog::default()
        },
    )
    .await;
    if let Err(err) = logged {
        tracing::warn!("add-on log failed account={}: {err}", account.code);
    }
    let done = match addon {
        ADDON_DAYS => fa_with("reseller_account.addon_days_done", &[("days", &quantity)]),
        ADDON_VOLUME => fa_with(
            "reseller_account.addon_volume_done",
            &[("size", &gb_label(quantity))],
        ),
        _ => fa_with("reseller_account.addon_users_done", &[("limit", &quote.after)]),
    };
    Ok((
        true,
        fa_with(
            "reseller_account.addon_done",
            &[("result", &done), ("amount", &fmt_int_commas(quote.total))],
        ),
    ))
}
