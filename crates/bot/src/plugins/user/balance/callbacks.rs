use crate::keyboards::registry::static_text;
use pgb_domain::models::Settings;
use pgb_domain::repo::{settings as settings_repo, user as user_repo, wallets as wallets_repo};
use pgb_services::Ctx;
use pgb_services::billing::direct_pay as direct_pay_service;
use pgb_services::billing::direct_pay_flow;
use pgb_services::billing::user_state::{clear_user, get_data, get_step, set_data, set_step};
use pgb_services::payments::receipts::phone_verify_required;
use pgb_services::payments::topup::{auto_card_available, manual_card_available, send_star_invoice};

use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult, stop_propagation};
use crate::keyboards::balance::{
    CryptoOptions, balance_flow_cancel_rows, create_inline_crypto_payment_buttons,
};
use crate::keyboards::home::bhome_buttons;
use crate::plugins::PluginContext;
use crate::plugins::user::balance::direct_pay::{CALLBACK_DIRECT_PAY_TOPUP, start_direct_pay_topup};
use crate::plugins::user::balance::keyboards;
use crate::plugins::user::balance::messages::{
    balance_flow_cancel, create_crypto_invoice_from_amount, default_text, fill, group_digits, is_truthy,
    manual_card_amount_pairs, remember_balance_flow_message, return_to_balance_menu_callback,
    return_to_home_menu, send_auto_card_invoice, settings_value, value_as_i64,
};
use crate::plugins::user::balance::states::*;
use crate::plugins::user::balance::texts;
use crate::shared::guards::callback_guards::notify_session_expired;
use crate::shared::utils::maintenance::block_if_bot_offline;
use crate::shared::utils::rate_limit::{DEFAULT_DEBOUNCE_SECONDS, debounce_callback};

async fn expect_step(ctx: &Ctx, event: &CallbackEvent, step: &str) -> anyhow::Result<bool> {
    if get_step(ctx, event.sender_id()).await.as_deref() == Some(step) {
        return Ok(true);
    }
    notify_session_expired(event).await?;
    Ok(false)
}

pub(super) async fn require_balance_payment_step(ctx: &Ctx, event: &CallbackEvent) -> anyhow::Result<bool> {
    expect_step(ctx, event, STEP_CART_B_CART).await
}

async fn request_phone_for_balance_payment(ctx: &Ctx, event: &CallbackEvent) -> HandlerResult {
    let _ = event.delete().await;

    event
        .respond(static_text(texts::PHONE_VERIFY_PROMPT))
        .buttons(keyboards::request_phone_keyboard()?)
        .send()
        .await?;
    set_step(ctx, event.sender_id(), STEP_CONF_NUMBER).await;
    Ok(())
}

async fn alert(event: &CallbackEvent, text: &str) -> HandlerResult {
    event.answer_alert(text).send().await?;
    Ok(())
}

async fn settings_or_default(ctx: &Ctx) -> Option<std::sync::Arc<Settings>> {
    settings_repo::get_settings(&ctx.app.db).await
}

async fn auto_card_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    if !require_balance_payment_step(&ctx, &event).await? {
        return Ok(());
    }
    let Some(settings) = settings_or_default(&ctx).await else {
        return stop_propagation();
    };
    if !settings.flag("auto_cart") {
        alert(&event, static_text(texts::PAYMENT_DISABLED_ALERT)).await?;
        return stop_propagation();
    }
    let user = user_repo::read_user(&ctx.app.db, user_id).await?;
    let safe = user.as_ref().and_then(|u| u.safe_mode).unwrap_or(false);
    if !auto_card_available(&settings, safe) {
        alert(&event, static_text(texts::AUTO_CARD_SAFE_DISABLED_ALERT)).await?;
        return stop_propagation();
    }
    let has_number = user
        .as_ref()
        .and_then(|u| u.number.as_deref())
        .is_some_and(|number| !number.is_empty());
    if has_number {
        if let Some(prefill) = direct_pay_flow::get_direct_pay_prefill_amount(&ctx, user_id).await {
            let amount = direct_pay_flow::clamp_deposit_amount(
                prefill,
                settings_value(Some(&settings), "auto_deposit_min"),
                settings_value(Some(&settings), "auto_deposit_max"),
            );
            set_data(&ctx, user_id, "mablagh", amount).await;
            send_auto_card_invoice(&ctx, &event, user_id, amount, &settings).await?;
            return stop_propagation();
        }
        let body = fill(
            static_text(texts::AUTO_CARD_AMOUNT_PROMPT_TEMPLATE),
            &[
                (
                    "min",
                    group_digits(settings_value(Some(&settings), "auto_deposit_min")),
                ),
                (
                    "max",
                    group_digits(settings_value(Some(&settings), "auto_deposit_max")),
                ),
            ],
        );
        event
            .edit(body)
            .buttons(balance_flow_cancel(&ctx).await)
            .send()
            .await?;
        remember_balance_flow_message(&ctx, user_id, i64::from(event.message_id())).await;
        set_step(&ctx, user_id, STEP_AUTO_CARD_2).await;
    } else {
        request_phone_for_balance_payment(&ctx, &event).await?;
    }
    stop_propagation()
}

async fn crypto_payments_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    if !require_balance_payment_step(&ctx, &event).await? {
        return Ok(());
    }
    let Some(settings) = settings_or_default(&ctx).await else {
        return stop_propagation();
    };
    if !settings.flag("arz_mode") {
        alert(&event, static_text(texts::PAYMENT_DISABLED_ALERT)).await?;
        return stop_propagation();
    }
    let db = &ctx.app.db;
    let trx = wallets_repo::get_wallet_by_type(db, "TRX").await.is_some();
    let usdt = wallets_repo::get_wallet_by_type(db, "USDT-TRC20").await.is_some();
    let usdt_ton = wallets_repo::get_wallet_by_type(db, "USDT-TON").await.is_some();
    let usdt_bep20 = wallets_repo::get_wallet_by_type(db, "USDT-BEP20").await.is_some();
    let ton = wallets_repo::get_wallet_by_type(db, "TON").await.is_some();
    let pol = wallets_repo::get_wallet_by_type(db, "POL").await.is_some();
    // Nano also needs its rate: with arz_nano at 0 no invoice can be priced
    let nano = wallets_repo::get_wallet_by_type(db, "NANO").await.is_some()
        && settings_value(Some(&settings), "arz_nano") > 0;
    if !(trx || usdt || usdt_ton || usdt_bep20 || ton || pol || nano) {
        alert(&event, static_text(texts::NO_CRYPTO_WALLET_ALERT)).await?;
        return stop_propagation();
    }
    let buttons = create_inline_crypto_payment_buttons(
        &ctx,
        CryptoOptions {
            trx,
            usdt,
            usdt_ton,
            usdt_bep20,
            ton,
            pol,
            nano,
        },
    )
    .await;
    event
        .edit(static_text(texts::CRYPTO_SELECT_PROMPT))
        .buttons(buttons)
        .send()
        .await?;
    remember_balance_flow_message(&ctx, event.sender_id(), i64::from(event.message_id())).await;
    stop_propagation()
}

async fn prompt_crypto_amount(
    ctx: &Ctx,
    event: &CallbackEvent,
    step: &str,
    currency_text: &str,
) -> HandlerResult {
    let settings = settings_or_default(ctx).await;
    let s = settings.as_deref();
    if !s.is_some_and(|s| s.flag("arz_mode")) {
        return alert(event, static_text(texts::PAYMENT_DISABLED_ALERT)).await;
    }
    let body = fill(
        static_text(texts::CRYPTO_AMOUNT_PROMPT_TEMPLATE),
        &[
            ("min", group_digits(settings_value(s, "crypto_deposit_min"))),
            ("max", group_digits(settings_value(s, "crypto_deposit_max"))),
            ("currency", currency_text.to_string()),
        ],
    );
    event
        .edit(body)
        .buttons(balance_flow_cancel(ctx).await)
        .send()
        .await?;
    remember_balance_flow_message(ctx, event.sender_id(), i64::from(event.message_id())).await;
    set_step(ctx, event.sender_id(), step).await;
    Ok(())
}

async fn crypto_currency_callback(
    event: CallbackEvent,
    currency: &str,
    step: &str,
    currency_text: &str,
) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    if !require_balance_payment_step(&ctx, &event).await? {
        return Ok(());
    }
    // The menu hides Nano without its rate, but an older menu can still carry the button.
    if currency == "nano" {
        let settings = settings_or_default(&ctx).await;
        if settings_value(settings.as_deref(), "arz_nano") <= 0 {
            alert(&event, static_text(texts::NO_CRYPTO_WALLET_ALERT)).await?;
            return stop_propagation();
        }
    }
    if let Some(prefill) = direct_pay_flow::get_direct_pay_prefill_amount(&ctx, event.sender_id()).await {
        let Some(settings) = settings_or_default(&ctx).await else {
            return stop_propagation();
        };
        if !settings.flag("arz_mode") {
            alert(&event, static_text(texts::PAYMENT_DISABLED_ALERT)).await?;
            return Ok(());
        }
        let amount = direct_pay_flow::clamp_deposit_amount(
            prefill,
            settings_value(Some(&settings), "crypto_deposit_min"),
            settings_value(Some(&settings), "crypto_deposit_max"),
        );
        set_data(&ctx, event.sender_id(), "mablagh", amount).await;
        create_crypto_invoice_from_amount(&ctx, &event, event.sender_id(), currency, amount).await?;
        return stop_propagation();
    }
    prompt_crypto_amount(&ctx, &event, step, currency_text).await?;
    stop_propagation()
}

async fn direct_pay_topup_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    if !start_direct_pay_topup(&event).await? {
        return_to_balance_menu_callback(event.ctx(), &event).await?;
    }
    stop_propagation()
}

async fn stars_payment_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    if !require_balance_payment_step(&ctx, &event).await? {
        return Ok(());
    }
    let Some(settings) = settings_or_default(&ctx).await else {
        return stop_propagation();
    };
    if !settings.flag("cart_sta") {
        alert(&event, static_text(texts::PAYMENT_DISABLED_ALERT)).await?;
        return stop_propagation();
    }
    if let Some(prefill) = direct_pay_flow::get_direct_pay_prefill_amount(&ctx, user_id).await {
        let amount = direct_pay_flow::clamp_deposit_amount(
            prefill,
            settings_value(Some(&settings), "crypto_deposit_min"),
            settings_value(Some(&settings), "crypto_deposit_max"),
        );
        set_data(&ctx, user_id, "mablagh", amount).await;
        event
            .respond("⏳")
            .buttons(bhome_buttons(&ctx, user_id).await?)
            .await?;
        send_star_invoice(&ctx, user_id, amount).await?;
        set_step(&ctx, user_id, STEP_HOME).await;
        return stop_propagation();
    }
    let body = fill(
        static_text(texts::STARS_AMOUNT_PROMPT_TEMPLATE),
        &[
            (
                "min",
                group_digits(settings_value(Some(&settings), "crypto_deposit_min")),
            ),
            (
                "max",
                group_digits(settings_value(Some(&settings), "crypto_deposit_max")),
            ),
        ],
    );
    event
        .edit(body)
        .buttons(balance_flow_cancel(&ctx).await)
        .send()
        .await?;
    remember_balance_flow_message(&ctx, user_id, i64::from(event.message_id())).await;
    set_step(&ctx, user_id, STEP_STARS_2).await;
    stop_propagation()
}

async fn manual_card_payment_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    if !require_balance_payment_step(&ctx, &event).await? {
        return Ok(());
    }
    let Some(settings) = settings_or_default(&ctx).await else {
        return stop_propagation();
    };
    let user = user_repo::read_user(&ctx.app.db, user_id).await?;
    let safe = user.as_ref().and_then(|u| u.safe_mode).unwrap_or(false);
    if !manual_card_available(&settings, safe) {
        alert(&event, static_text(texts::PAYMENT_DISABLED_ALERT)).await?;
        return stop_propagation();
    }
    if !phone_verify_required(&settings, user.as_ref()) {
        if let Some(prefill) = direct_pay_flow::get_direct_pay_prefill_amount(&ctx, user_id).await {
            let amount = direct_pay_flow::clamp_deposit_amount(
                prefill,
                settings_value(Some(&settings), "manual_deposit_min"),
                settings_value(Some(&settings), "manual_deposit_max"),
            );
            set_data(&ctx, user_id, "mablagh", amount).await;
            let pairs = manual_card_amount_pairs(&ctx, amount, Some(&settings)).await;
            let body = fill(&default_text(&ctx, "manual_card_info").await, &pairs);
            event
                .edit(body)
                .buttons(keyboards::manual_card_channel_info_rows(&ctx).await)
                .send()
                .await?;
            remember_balance_flow_message(&ctx, user_id, i64::from(event.message_id())).await;
            set_step(&ctx, user_id, STEP_CART_B_CART2).await;
            return stop_propagation();
        }
        let pairs = manual_card_amount_pairs(&ctx, 0, Some(&settings)).await;
        let body = fill(&default_text(&ctx, "manual_card_amount_request").await, &pairs);
        event
            .edit(body)
            .buttons(balance_flow_cancel_rows(&ctx).await)
            .send()
            .await?;
        remember_balance_flow_message(&ctx, user_id, i64::from(event.message_id())).await;
        set_step(&ctx, user_id, STEP_CART_B_CART_AMOUNT).await;
    } else {
        request_phone_for_balance_payment(&ctx, &event).await?;
    }
    stop_propagation()
}

async fn manual_card_send_photo_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    if get_step(&ctx, user_id).await.as_deref() != Some(STEP_CART_B_CART2) {
        notify_session_expired(&event).await?;
        return Ok(());
    }
    let mablagh = value_as_i64(&get_data(&ctx, user_id, "mablagh").await).filter(|v| *v != 0);
    let Some(mablagh) = mablagh else {
        alert(&event, static_text(texts::ENTER_AMOUNT_FIRST_ALERT)).await?;
        return stop_propagation();
    };
    let settings = settings_or_default(&ctx).await;
    let pairs = manual_card_amount_pairs(&ctx, mablagh, settings.as_deref()).await;
    let body = fill(&default_text(&ctx, "manual_card_receipt_request").await, &pairs);
    event
        .edit(body)
        .buttons(balance_flow_cancel_rows(&ctx).await)
        .send()
        .await?;
    remember_balance_flow_message(&ctx, user_id, i64::from(event.message_id())).await;
    set_step(&ctx, user_id, STEP_MABLAGH_SHARJ).await;
    stop_propagation()
}

async fn balance_flow_cancel_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let step = get_step(&ctx, user_id).await;
    if !step
        .as_deref()
        .is_some_and(|s| BALANCE_FLOW_CANCEL_STEPS.contains(&s))
    {
        alert(&event, static_text(texts::FLOW_NOT_CANCELLABLE_ALERT)).await?;
        return stop_propagation();
    }
    if is_truthy(&get_data(&ctx, user_id, DIRECT_PAY_ACTIVE_KEY).await) {
        direct_pay_service::cancel_direct_pay_and_notify(&ctx, user_id).await;
        clear_user(&ctx, user_id).await;
    }
    return_to_balance_menu_callback(&ctx, &event).await?;
    stop_propagation()
}

async fn balance_return_home_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    return_to_home_menu(&ctx, &event).await?;
    stop_propagation()
}

async fn back_to_balance_handler(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    return_to_balance_menu_callback(&ctx, &event).await?;
    stop_propagation()
}

pub async fn back_to_balance_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    return_to_balance_menu_callback(&ctx, &event).await
}

async fn cart_b_cart_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    if !expect_step(&ctx, &event, STEP_CART_B_CART).await? {
        return Ok(());
    }
    return_to_balance_menu_callback(&ctx, &event).await?;
    stop_propagation()
}

pub fn register(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_callback(
        CallbackFilter::new().data(CALLBACK_AUTO_CARD),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, auto_card_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data(CALLBACK_CRYPTO),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, crypto_payments_callback),
    )?;
    let currencies: [(&str, &str, &str, &str); 7] = [
        (
            CALLBACK_CRYPTO_TRX,
            "trx",
            STEP_CRYPTO_TRX_2,
            static_text(texts::CRYPTO_TRX_CURRENCY),
        ),
        (
            CALLBACK_CRYPTO_USDT_TRC20,
            "usdt-trc20",
            STEP_CRYPTO_USDT_TRC20_2,
            static_text(texts::CRYPTO_USDT_TRC20_CURRENCY),
        ),
        (
            CALLBACK_CRYPTO_USDT_TON,
            "usdt-ton",
            STEP_CRYPTO_USDT_TON_2,
            static_text(texts::CRYPTO_USDT_TON_CURRENCY),
        ),
        (
            CALLBACK_CRYPTO_USDT_BEP20,
            "usdt-bep20",
            STEP_CRYPTO_USDT_BEP20_2,
            static_text(texts::CRYPTO_USDT_BEP20_CURRENCY),
        ),
        (
            CALLBACK_CRYPTO_TON,
            "ton",
            STEP_CRYPTO_TON_2,
            static_text(texts::CRYPTO_TON_CURRENCY),
        ),
        (
            CALLBACK_CRYPTO_POL,
            "pol",
            STEP_CRYPTO_POL_2,
            static_text(texts::CRYPTO_POL_CURRENCY),
        ),
        (
            CALLBACK_CRYPTO_NANO,
            "nano",
            STEP_CRYPTO_NANO_2,
            static_text(texts::CRYPTO_NANO_CURRENCY),
        ),
    ];
    for (data, currency, step, currency_text) in currencies {
        plugin.on_callback(
            CallbackFilter::new().data(data),
            debounce_callback(DEFAULT_DEBOUNCE_SECONDS, move |event| {
                crypto_currency_callback(event, currency, step, currency_text)
            }),
        )?;
    }
    plugin.on_callback(
        CallbackFilter::new().data(CALLBACK_DIRECT_PAY_TOPUP),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, direct_pay_topup_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data(CALLBACK_STARS),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, stars_payment_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data(CALLBACK_CART_PAYMENT),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, manual_card_payment_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data(CALLBACK_CART_PAYMENT_SENDPHOTO),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, manual_card_send_photo_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data(CALLBACK_FLOW_CANCEL),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, balance_flow_cancel_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data(CALLBACK_RETURN_HOME),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, balance_return_home_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data(CALLBACK_BACK_TO_BALANCE),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, back_to_balance_handler),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data(CALLBACK_CART_B_CART),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, cart_b_cart_callback),
    )?;
    Ok(())
}
