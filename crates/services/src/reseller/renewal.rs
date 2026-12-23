use pgb_core::i18n::{fa, fa_with};
use pgb_domain::format::{PyNum, format_size, time_date};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_domain::repo::{discount_codes, reseller_accounts, reseller_plans, user as user_repo};
use serde_json::{Map, Value};

use super::logging::{EVENT_RENEW, ResellerLog, send_reseller_log, size_line};
use super::plan_rules::is_renewable;
use super::pricing::calculate_purchase_price;
use crate::billing::refund::give_back;
use crate::billing::renewal::save_with_retry;
use crate::billing::reseller_purchase::compute_data_limit;
use crate::billing::sticky_discount::claim_discount_use;
use crate::panels::admins::{activate_reseller_admin, get_reseller_admin, set_reseller_admin_limit};
use crate::panels::load_panel;
use crate::users::locks::with_reseller_account_lock;
use crate::{Ctx, LogText};

pub async fn renew_reseller_account(
    ctx: &Ctx,
    account_code: i64,
    plan_id: i64,
    telegram_id: i64,
    discount_code: Option<&str>,
    actor_id: Option<i64>,
) -> anyhow::Result<(bool, String)> {
    let renewal = renew_locked(ctx, account_code, plan_id, telegram_id, discount_code, actor_id);
    with_reseller_account_lock(ctx, account_code, renewal)
        .await
        .unwrap_or_else(|| Ok((false, fa("reseller.in_progress").into())))
}

async fn renew_locked(
    ctx: &Ctx,
    account_code: i64,
    plan_id: i64,
    telegram_id: i64,
    discount_code: Option<&str>,
    actor_id: Option<i64>,
) -> anyhow::Result<(bool, String)> {
    let db = &ctx.app.db;
    let account = match reseller_accounts::get_account(db, account_code).await {
        Ok(account) => account,
        Err(message) => return Ok((false, message)),
    };
    if account.telegram_id != telegram_id {
        return Ok((false, fa("reseller_account.not_owner").into()));
    }
    if !is_renewable(&account.pricing_mode) {
        return Ok((false, fa("reseller_account.not_renewable").into()));
    }
    if account.status == "admin_paused" {
        return Ok((false, fa("api_resellers.paused_by_admin").into()));
    }
    if account.plan_id.is_none_or(|id| id == 0 || id != plan_id) {
        return Ok((false, fa("api_resellers.renew_own_plan_only").into()));
    }
    let Some(plan) = reseller_plans::get_plan(db, plan_id).await else {
        return Ok((false, fa("api_resellers.account_plan_not_found").into()));
    };
    if plan.pricing_mode != account.pricing_mode || plan.panel_code != account.panel_code {
        return Ok((false, fa("api_resellers.plan_mismatch").into()));
    }

    let base_price = calculate_purchase_price(&plan, None);
    if base_price <= 0 {
        return Ok((false, fa("api_resellers.bad_plan_price").into()));
    }
    let discount_code = discount_code.filter(|code| !code.is_empty());
    let mut charge = base_price;
    if let Some(code) = discount_code {
        match discount_codes::validate_discount_code(db, code, Some(telegram_id)).await {
            Ok(discount) => {
                let percent = discount.discount_percentage as f64;
                charge = ((base_price as f64 - base_price as f64 * percent / 100.0).trunc() as i64).max(0);
            }
            Err(message) => return Ok((false, message.to_string())),
        }
    }

    let Some(user) = user_repo::read_user(db, telegram_id).await? else {
        return Ok((false, fa("reseller.user_not_found").into()));
    };
    let insufficient = || {
        fa_with(
            "reseller_account.not_enough",
            &[("amount", &fmt_int_commas(charge))],
        )
    };
    if user.amount.unwrap_or(0) < charge {
        return Ok((false, insufficient()));
    }
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        return Ok((false, fa("manage_user.panel_not_found").into()));
    };
    let Some(current) = get_reseller_admin(ctx, &mut panel, account.panel_admin_id).await? else {
        return Ok((false, fa("reseller_account.admin_not_found").into()));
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
    let account_expire = if plan.duration > 0 {
        let now = time_date(None)?.stamp;
        let base = account.expiration_time.filter(|t| *t != 0).unwrap_or(now);
        Some(base.max(now) + plan.duration * 86400)
    } else {
        account.expiration_time
    };

    if let Some(code) = discount_code
        && !claim_discount_use(ctx, code, telegram_id).await
    {
        return Ok((false, fa("api_services.discount_used_up").into()));
    }
    let change = Change {
        ref_type: Some("reseller_account".into()),
        ..Change::new(Reason::ResellerRenew)
    };
    let debited = user_repo::debit_money_if_sufficient(db, telegram_id, charge, &change).await;
    let Ok(Some(_)) = debited else {
        if let Some(code) = discount_code {
            discount_codes::release_discount_use(db, code, telegram_id).await;
        }
        debited?;
        return Ok((false, insufficient()));
    };

    let applied = async {
        if let Some(limit) = new_limit {
            set_reseller_admin_limit(ctx, &mut panel, account.panel_admin_id, limit).await?;
        }
        if let Err(err) = activate_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
            tracing::warn!("renew activate admin failed code={}: {err}", account.code);
        }
        let data_limit = new_limit.or(account.data_limit);
        // The panel is already renewed, so a failed save is not refunded.
        let saved = save_with_retry(|| {
            reseller_accounts::update_account(
                db,
                account.code,
                vec![
                    ("plan_id", plan.id.into()),
                    ("expiration_time", account_expire.into()),
                    ("data_limit", data_limit.into()),
                    ("status", "active".into()),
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
        anyhow::Ok(())
    }
    .await;
    if let Err(err) = applied {
        let refund_balance = give_back(ctx, telegram_id, charge, &change, discount_code).await;
        tracing::warn!(
            "Reseller renewal rolled back balance account={} user={telegram_id} refund_balance={refund_balance:?} error={err}",
            account.code
        );
        return Ok((false, fa("services.renewal_refunded").into()));
    }

    let renewed = reseller_accounts::get_account(db, account.code)
        .await
        .unwrap_or_else(|_| account.clone());
    let added_size = format_size(Some(PyNum::Int(added_bytes)), 0);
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
    if let Some(code) = discount_code {
        extra.push(LogText::t(
            "admin_logs.reseller_discount_code",
            &[("code", &code)],
        ));
    }
    let mut data = Map::new();
    data.insert("amount".into(), Value::from(charge));
    data.insert("added_bytes".into(), Value::from(added_bytes));
    data.insert("added_days".into(), Value::from(plan.duration));
    data.insert(
        "discount_code".into(),
        discount_code.map_or(Value::Null, Value::from),
    );
    let logged = send_reseller_log(
        ctx,
        ResellerLog {
            title: "admin_logs.reseller_renewed",
            account: Some(&renewed),
            actor_id: Some(actor_id.filter(|id| *id != 0).unwrap_or(telegram_id)),
            extra_lines: extra,
            event: Some(EVENT_RENEW),
            data: Some(data),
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
            &[("size", &added_size)],
        ));
    }
    if plan.duration != 0 {
        success.push_str(&fa_with(
            "reseller_account.renewed_days",
            &[("days", &plan.duration)],
        ));
    }
    Ok((true, success))
}
