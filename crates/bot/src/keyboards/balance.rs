use pgb_domain::models::Settings;
use pgb_domain::repo::referral;
use pgb_services::Ctx;
use pgb_services::payments::{ir_gateways, tonpays, topup};

use super::common::{keyboard_button_plain, styled_callback_button};
use super::markup::{InlineButton, InlineRows};
use super::registry::ir_gateway_button_key;

pub const IR_GATEWAY_PAY_PREFIX: &str = "irgw_pay:";

fn bonus_label_suffix(enabled: bool, percent: i64) -> String {
    if enabled && percent > 0 {
        format!(" 🎁 +{percent}%")
    } else {
        String::new()
    }
}

async fn balance_button(ctx: &Ctx, key: &str, data: impl Into<Vec<u8>>) -> InlineButton {
    let (text, style) = keyboard_button_plain(&ctx.app.db, key).await;
    styled_callback_button(text, data, style)
}

async fn bonus_balance_button(
    ctx: &Ctx,
    key: &str,
    data: impl Into<Vec<u8>>,
    bonus_enabled: bool,
    bonus_percent: i64,
    prefix: &str,
) -> InlineButton {
    let (text, style) = keyboard_button_plain(&ctx.app.db, key).await;
    let text = format!(
        "{prefix}{text}{}",
        bonus_label_suffix(bonus_enabled, bonus_percent)
    );
    styled_callback_button(text, data, style)
}

fn bonus_of(settings: &Settings, enabled_key: &str, percent_key: &str) -> (bool, i64) {
    (
        settings.flag(enabled_key),
        settings.get_i64(percent_key).unwrap_or(0),
    )
}

pub async fn create_inline_cartbcard(
    ctx: &Ctx,
    safe: bool,
    settings: &Settings,
    user_id: Option<i64>,
) -> InlineRows {
    let mut buttons: InlineRows = Vec::new();

    if settings.flag("cart_sta") {
        let (enabled, percent) = bonus_of(settings, "stars_bonus_enabled", "stars_bonus_percent");
        buttons.push(vec![
            bonus_balance_button(ctx, "in.balance.stars", "StarsPayment", enabled, percent, "").await,
        ]);
    }

    if tonpays::is_ready(settings) {
        let (enabled, percent) = bonus_of(settings, "tonpays_bonus_enabled", "tonpays_bonus_percent");
        buttons.push(vec![
            bonus_balance_button(ctx, "in.balance.tonpays", "TonPaysPayment", enabled, percent, "").await,
        ]);
    }

    for provider in ir_gateways::available_gateways(ctx, settings, user_id) {
        let key = provider.key();
        let percent = ir_gateways::deposit_bonus_percent(settings, key);
        let prefix = if ir_gateways::is_sandbox(settings, key) {
            "🧪 "
        } else {
            ""
        };
        buttons.push(vec![
            bonus_balance_button(
                ctx,
                &ir_gateway_button_key(key),
                format!("{IR_GATEWAY_PAY_PREFIX}{key}"),
                percent > 0,
                percent,
                prefix,
            )
            .await,
        ]);
    }

    if settings.flag("arz_mode") {
        let (enabled, percent) = bonus_of(settings, "crypto_bonus_enabled", "crypto_bonus_percent");
        buttons.push(vec![
            bonus_balance_button(ctx, "in.balance.crypto", "CryptoPayments", enabled, percent, "").await,
        ]);
    }

    if topup::manual_card_available(settings, safe) {
        let (enabled, percent) = bonus_of(settings, "manual_bonus_enabled", "manual_bonus_percent");
        buttons.push(vec![
            bonus_balance_button(ctx, "in.balance.manual", "cart_payment", enabled, percent, "").await,
        ]);
    }

    if topup::auto_card_available(settings, safe) {
        let (enabled, percent) = bonus_of(settings, "auto_bonus_enabled", "auto_bonus_percent");
        let auto = bonus_balance_button(ctx, "in.balance.auto", "AutoCardToCard", enabled, percent, "").await;
        let index = buttons.len().min(2);
        buttons.insert(index, vec![auto]);
    }

    if buttons.is_empty() {
        buttons.push(vec![
            balance_button(ctx, "in.balance.disabled", "no_action").await,
        ]);
    }

    if referral::is_referral_enabled(&ctx.app.db).await {
        buttons.push(vec![
            balance_button(ctx, "in.balance.referral", "referral_invite_friends").await,
        ]);
    }
    buttons.push(vec![balance_back_home_button(ctx).await]);
    buttons
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CryptoOptions {
    pub trx: bool,
    pub usdt: bool,
    pub usdt_ton: bool,
    pub usdt_bep20: bool,
    pub ton: bool,
    pub pol: bool,
    pub nano: bool,
}

pub async fn create_inline_crypto_payment_buttons(ctx: &Ctx, options: CryptoOptions) -> InlineRows {
    let entries = [
        (options.trx, "in.balance.trx", "CryptoPayments_TRX"),
        (options.usdt, "in.balance.usdt", "CryptoPayments_USDT"),
        (options.usdt_ton, "in.balance.usdt_ton", "CryptoPayments_USDT_TON"),
        (
            options.usdt_bep20,
            "in.balance.usdt_bep20",
            "CryptoPayments_USDT_BEP20",
        ),
        (options.ton, "in.balance.ton", "CryptoPayments_TON"),
        (options.pol, "in.balance.pol", "CryptoPayments_POL"),
        (options.nano, "in.balance.nano", "CryptoPayments_NANO"),
    ];
    let mut buttons: InlineRows = Vec::new();
    for (shown, key, data) in entries {
        if shown {
            buttons.push(vec![balance_button(ctx, key, data).await]);
        }
    }
    buttons.push(vec![
        balance_button(ctx, "in.balance.crypto_back", "cart_b_cart").await,
    ]);
    buttons
}

pub async fn balance_send_receipt_button(ctx: &Ctx) -> InlineButton {
    balance_button(ctx, "in.balance.send_receipt", "cart_payment_sendphoto").await
}

pub async fn balance_flow_cancel_button(ctx: &Ctx) -> InlineButton {
    balance_button(ctx, "in.balance.flow_cancel", "balance_flow_cancel").await
}

pub async fn balance_flow_cancel_rows(ctx: &Ctx) -> InlineRows {
    vec![vec![balance_flow_cancel_button(ctx).await]]
}

pub async fn balance_back_home_button(ctx: &Ctx) -> InlineButton {
    balance_button(ctx, "in.balance.back_home", "balance_return_home").await
}
