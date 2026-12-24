use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, Placeholder, fa_with};
use pgb_domain::format::conversions::{convert_storage, convert_storage_in};
use pgb_domain::format::{PyNum, format_size_in, time_date};
use pgb_domain::models::{Plan, Service};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::services::{ServiceLookup, get_service};
use pgb_domain::repo::{discount_codes, panels, plans};
use pgb_telegram::ParseMode;
use serde_json::Value;

use super::direct_pay::bot_text;
use super::panel_tools::panel_client;
use super::renewal::{
    PaidRenewal, PaidRenewalError, PanelUsage, days_left, execute_paid_service_renewal, fetch_panel_user,
    volume_text,
};
use super::sticky_discount::claim_discount_use;
use super::user_state::clear_user;
use super::vpn_purchase::refuse;
use crate::payments::support::{log_type, py_int, py_str, send_text, truthy};
use crate::users::locks::with_service_lock;
use crate::{Ctx, LogText};

pub struct VpnRenew {
    pub user_id: i64,
    pub amount: i64,
    pub service_code: Value,
    pub plan_id: Value,
    pub panel_code: Value,
    pub discount_code: Option<String>,
    pub config_name: Value,
}

pub fn plan_fits_service(plan: &Plan, service: &Service) -> bool {
    match service.in_panel {
        Some(code) if code != 0 => plan.panel_code == code,
        _ => true,
    }
}

pub async fn create_vpn_renew_for_user(ctx: &Ctx, order: VpnRenew) -> anyhow::Result<(bool, String)> {
    let db = &ctx.app.db;
    let fail = |code: &str| Ok((false, code.to_string()));
    let user_id = order.user_id;
    let amount = order.amount;
    if order.service_code.is_null() || order.panel_code.is_null() || order.plan_id.is_null() {
        return fail("missing_context");
    }
    let (Some(plan_id), Some(service_code)) = (py_int(&order.plan_id), py_int(&order.service_code)) else {
        return fail("invalid_ids");
    };
    let Some(plan) = plans::get_plan(db, plan_id).await else {
        return fail("plan_not_found");
    };
    let ServiceLookup::Found(service) = get_service(db, service_code).await else {
        return fail("service_not_found");
    };
    if service.id != Some(user_id) {
        return fail("not_owner");
    }
    if service.is_test == Some(true) {
        return fail("test_service");
    }
    if !plan_fits_service(&plan, &service) {
        return fail("plan_not_found");
    }
    let panel = match service.in_panel.or_else(|| py_int(&order.panel_code)) {
        Some(code) => panels::get_panel_by_code(db, code).await?,
        None => None,
    };
    let Some(panel) = panel else {
        return fail("panel_not_found");
    };

    let discount_code = order.discount_code.clone();
    if let Some(code) = &discount_code
        && let Err(message) = claim_discount_use(ctx, code, user_id).await
    {
        return refuse(ctx, user_id, "discount_unavailable", message).await;
    }

    let renewed = async {
        let client = panel_client(&panel);
        let panel_user = fetch_panel_user(&client, &service).await?;
        execute_paid_service_renewal(
            ctx,
            &service,
            &panel,
            &plan,
            amount,
            &PanelUsage::from(&panel_user),
        )
        .await
    };
    let renewed = with_service_lock(ctx, service.code, renewed)
        .await
        .unwrap_or_else(|| Err(anyhow::anyhow!("another change of the service is running")));
    let PaidRenewal {
        data_limit: new_limit,
        balance: new_balance,
        expire,
    } = match renewed {
        Ok(result) => result,
        Err(err) => {
            if let Some(code) = &discount_code {
                discount_codes::release_discount_use(db, code, user_id).await;
            }
            if err.downcast_ref::<PaidRenewalError>().is_some() {
                tracing::warn!("direct_pay renew PaidRenewalError user={user_id}: {err}");
                return fail("insufficient_or_debit");
            }
            tracing::error!("direct_pay renew failed user={user_id}: {err:#}");
            return fail("renew_error");
        }
    };

    let plan_name = convert_storage(
        PyNum::Float(plan.storage),
        Some(&plan.plan_type),
        Some(&plan.data_limit_reset_strategy),
        false,
    );
    let plan_name_with_limit = if plan.ip_limit > 0 {
        fa_with(
            "services.plan_users_bracket",
            &[("plan", &plan_name), ("count", &plan.ip_limit)],
        )
    } else {
        plan_name.clone()
    };
    let config_name = if truthy(&order.config_name) {
        py_str(&order.config_name)
    } else {
        service.username.clone()
    };
    let days = days_left(expire, plan.duration);
    let text = bot_text(ctx, user_id, "renewal_success_text")
        .await
        .replace("{service_code}", &service_code.to_string())
        .replace("{config_name}", &config_name)
        .replace("{plan_name}", &plan_name_with_limit)
        .replace("{new_volume}", &volume_text(new_limit, 0))
        .replace(
            "{expiration_date}",
            &fa_with("services.days_later", &[("days", &days)]),
        )
        .replace("{price}", &fmt_int_commas(amount))
        .replace("{new_balance}", &fmt_int_commas(new_balance));

    let stamp = time_date(None)?;
    let render = |lang: &str| {
        let volume = convert_storage_in(
            PyNum::Float(plan.storage),
            Some(&plan.plan_type),
            Some(&plan.data_limit_reset_strategy),
            false,
            lang,
        );
        let new_volume = format_size_in(Some(PyNum::Int(new_limit)), 2, lang);
        let full_price = fmt_int_commas(plan.price.trunc() as i64);
        let (price, balance) = (fmt_int_commas(amount), fmt_int_commas(new_balance));
        let mut values: Vec<Placeholder<'_>> = vec![
            ("user_id", &user_id),
            ("date", &stamp.mf),
            ("jalali_date", &stamp.jf),
            ("code", &service_code),
            ("volume", &volume),
            ("new_volume", &new_volume),
            ("days", &days),
            ("price", &price),
            ("balance", &balance),
        ];
        let key = match &discount_code {
            Some(code) => {
                values.push(("discount_code", code));
                values.push(("full_price", &full_price));
                "admin_logs.renewed_direct_with_discount"
            }
            None => "admin_logs.renewed_direct",
        };
        values.push(("name", &config_name));
        I18n::global().t(key, Some(lang), &values)
    };
    let log = LogText::new(render(DEFAULT_LANGUAGE), render("en")).about(user_id);

    if let Err(err) = send_text(ctx, user_id, &text, ParseMode::CustomMarkdown, None).await {
        tracing::warn!("direct_pay renew notify user={user_id}: {err}");
    }
    ctx.enqueue_log_markdown(log_type::OTHER, log).await;
    clear_user(ctx, user_id).await;
    Ok((true, String::new()))
}
