use pgb_core::i18n::{fa, fa_with};
use pgb_domain::models::{ResellerPlan, Settings};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{discount_codes, reseller_plans, settings, user as user_repo};

use super::plan_rules::panel_reseller_sale_enabled;
use super::pricing::{
    calculate_purchase_price, is_prepaid, pricing_mode_label, requires_volume_input,
    requires_wallet_for_purchase,
};
use crate::Ctx;
use crate::billing::reseller_purchase::validate_volume;
use crate::panels::admins::find_admin_by_username;
use crate::panels::{Panel, load_panel};

pub fn username_lookup_failed_message() -> &'static str {
    fa("reseller_account.lookup_failed")
}

#[derive(Debug, Clone, Copy)]
pub struct UsernameLookupFailed;

pub async fn admin_username_exists(
    ctx: &Ctx,
    panel: &mut Panel,
    username: &str,
) -> Result<bool, UsernameLookupFailed> {
    match find_admin_by_username(ctx, panel, username).await {
        Ok(found) => Ok(found.is_some()),
        Err(err) => {
            tracing::error!(
                "Panel admin lookup failed username={username} panel={}: {err}",
                panel.code()
            );
            Err(UsernameLookupFailed)
        }
    }
}

pub fn sale_open(settings: Option<&Settings>) -> bool {
    settings.is_some_and(|s| s.flag("sale_mode") && s.flag("reseller_sale_mode"))
}

pub async fn reseller_sale_open(ctx: &Ctx) -> bool {
    sale_open(settings::get_settings(&ctx.app.db).await.as_deref())
}

#[derive(Debug, Clone)]
pub struct PriceQuote {
    pub base_price: i64,
    pub final_price: i64,
    pub discount_percent: i64,
    pub discount_code: Option<String>,
}

pub async fn apply_reseller_discount(
    ctx: &Ctx,
    user_id: i64,
    base_price: i64,
    code: Option<&str>,
) -> Result<PriceQuote, String> {
    let code = code.unwrap_or("").trim().to_uppercase();
    if code.is_empty() {
        return Ok(PriceQuote {
            base_price,
            final_price: base_price,
            discount_percent: 0,
            discount_code: None,
        });
    }
    let discount = discount_codes::validate_discount_code(&ctx.app.db, &code, Some(user_id))
        .await
        .map_err(|message| {
            if message.is_empty() {
                fa("reseller_account.bad_discount").to_string()
            } else {
                message.to_string()
            }
        })?;
    let percent = discount.discount_percentage as f64;
    let final_price = ((base_price as f64 - base_price as f64 * percent / 100.0).trunc() as i64).max(0);
    Ok(PriceQuote {
        base_price,
        final_price,
        discount_percent: percent.trunc() as i64,
        discount_code: Some(discount.code),
    })
}

pub struct PurchaseQuote {
    pub panel: Panel,
    pub plan: ResellerPlan,
    pub volume: Option<f64>,
    pub price: PriceQuote,
    pub wallet_error: Option<String>,
}

pub async fn min_wallet_error(
    ctx: &Ctx,
    plan: &ResellerPlan,
    user_id: i64,
) -> anyhow::Result<Option<String>> {
    if !requires_wallet_for_purchase(plan) {
        return Ok(None);
    }
    let Some(settings) = settings::get_settings(&ctx.app.db).await else {
        return Ok(None);
    };
    let user = user_repo::read_user(&ctx.app.db, user_id).await?;
    let min_balance = settings.get_i64("reseller_min_wallet_balance").unwrap_or(0);
    match user {
        Some(user) if user.amount.unwrap_or(0) < min_balance => Ok(Some(fa_with(
            "reseller_account.min_wallet",
            &[
                ("mode", &pricing_mode_label(&plan.pricing_mode)),
                ("amount", &fmt_int_commas(min_balance)),
            ],
        ))),
        _ => Ok(None),
    }
}

pub async fn quote_reseller_purchase(
    ctx: &Ctx,
    user_id: i64,
    panel_code: i64,
    plan_id: i64,
    volume: Option<f64>,
    discount_code: Option<&str>,
) -> anyhow::Result<Result<PurchaseQuote, String>> {
    if !reseller_sale_open(ctx).await {
        return Ok(Err(fa("reseller_account.sale_closed").into()));
    }
    let panel = load_panel(ctx, panel_code)
        .await?
        .filter(|panel| panel_reseller_sale_enabled(&panel.row));
    let Some(panel) = panel else {
        return Ok(Err(fa("api_resellers.panel_not_for_sale").into()));
    };
    let plan = reseller_plans::get_plan(&ctx.app.db, plan_id)
        .await
        .filter(|plan| plan.enable && plan.panel_code == panel_code);
    let Some(plan) = plan else {
        return Ok(Err(fa("reseller.plan_not_found").into()));
    };

    let volume = if requires_volume_input(&plan) {
        let Some(volume) = volume else {
            return Ok(Err(fa("reseller.volume_missing").into()));
        };
        let (ok, error) = validate_volume(&plan, volume);
        if !ok {
            return Ok(Err(error));
        }
        Some(volume)
    } else {
        None
    };

    if discount_code.is_some_and(|code| !code.is_empty()) && !is_prepaid(&plan) {
        return Ok(Err(fa("reseller.discount_not_allowed").into()));
    }
    let price = match apply_reseller_discount(
        ctx,
        user_id,
        calculate_purchase_price(&plan, volume),
        discount_code,
    )
    .await
    {
        Ok(price) => price,
        Err(error) => return Ok(Err(error)),
    };
    let wallet_error = min_wallet_error(ctx, &plan, user_id).await?;
    Ok(Ok(PurchaseQuote {
        panel,
        plan,
        volume,
        price,
        wallet_error,
    }))
}

pub fn purchase_error_message(error: &str) -> &'static str {
    match error {
        "missing_context" => fa("reseller.incomplete"),
        "plan_unavailable" => fa("reseller_account.plan_unavailable"),
        "panel_not_found" => fa("manage_user.panel_not_found"),
        "username_lookup_failed" => username_lookup_failed_message(),
        "username_exists" => fa("reseller_account.username_taken"),
        "discount_unavailable" => fa("api_services.discount_used_up"),
        "insufficient_balance" => fa("services.wallet_short"),
        "panel_create_failed" => fa("reseller_account.create_failed"),
        "account_insert_failed" => fa("reseller_account.save_failed"),
        _ => "",
    }
}
