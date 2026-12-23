use crate::keyboards::registry::is_menu_button;
use crate::keyboards::registry::static_text;
use pgb_core::i18n::{fa, is_text, tr};
use pgb_services::LogText;
use std::collections::HashSet;
use std::sync::Arc;

use grammers_tl_types as tl;
use pgb_core::time::now_secs;
use pgb_domain::models::Settings;
use pgb_domain::repo::{
    auto_card as auto_card_repo, cards as cards_repo, cryptopayments as crypto_repo,
    settings as settings_repo, user as user_repo, wallets as wallets_repo,
};
use pgb_domain::texts::{default_bot_text, get_bot_text};
use pgb_services::Ctx;
use pgb_services::billing::direct_pay as direct_pay_service;
use pgb_services::billing::media::{TELEGRAM_CAPTION_LIMIT, create_qr_code};
use pgb_services::billing::user_state::{clear_user, get_data, get_step, set_data, set_step};
use pgb_services::payments::crypto::CRYPTO_INVOICE_TTL_SECONDS;
use pgb_services::payments::support::log_type;
use pgb_services::payments::topup::{create_auto_card_invoice, crypto_amount_with_tax, send_star_invoice};
use pgb_telegram::FileSource;
use rand::seq::IndexedRandom;
use serde_json::Value;

use crate::framework::{
    CallbackEvent, EventCommon, HandlerResult, IntoMarkup, MessageEvent, MessageFilter, SentMessage,
    stop_propagation,
};
use crate::keyboards::InlineRows;
use crate::keyboards::balance::{balance_flow_cancel_rows, create_inline_cartbcard};
use crate::keyboards::common::is_keyboard_config_step;
use crate::keyboards::home::bhome_buttons;
use crate::plugins::PluginContext;
use crate::plugins::user::balance::keyboards;
use crate::plugins::user::balance::states::*;
use crate::plugins::user::balance::texts;
use crate::plugins::user::user_lang;
use crate::shared::guards::channel_gate::parse_start_param;
use crate::shared::utils::maintenance::bot_is_offline;
use crate::shared::utils::media::Respond;

pub const USDT_TRC20: &str = "USDT-TRC20";
pub const USDT_TON: &str = "USDT-TON";
pub const USDT_BEP20: &str = "USDT-BEP20";
pub const USDT_TRC20_CONTRACT: &str = "TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t";
pub const USDT_TON_JETTON: &str = "EQCxE6mUtQJKFnGfaROTKOt1lZbDiiX1kCixRv7Nw2Id_sDs";
pub const USDT_BEP20_CONTRACT: &str = "0x55d398326f99059fF775485246999027B3197955";

const ORDER_ALLOCATE_ATTEMPTS: usize = 10;
const PENDING_ORDER_LIMIT: i64 = 3;

const CRYPTO_STEP_CURRENCIES: [(&str, &str); 7] = [
    (STEP_CRYPTO_TRX_2, "trx"),
    (STEP_CRYPTO_USDT_TRC20_2, "usdt-trc20"),
    (STEP_CRYPTO_USDT_TON_2, "usdt-ton"),
    (STEP_CRYPTO_USDT_BEP20_2, "usdt-bep20"),
    (STEP_CRYPTO_TON_2, "ton"),
    (STEP_CRYPTO_POL_2, "pol"),
    (STEP_CRYPTO_NANO_2, "nano"),
];

pub fn settings_value(settings: Option<&Settings>, key: &str) -> i64 {
    settings.and_then(|s| s.get_i64(key)).unwrap_or(0)
}

pub fn settings_text(settings: Option<&Settings>, key: &str) -> String {
    settings.and_then(|s| s.get_str(key)).unwrap_or_default()
}

pub fn group_digits(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if value < 0 { format!("-{out}") } else { out }
}

fn py_float(value: f64) -> String {
    let text = format!("{value}");
    if text.contains('.') || text.contains('e') {
        text
    } else {
        format!("{text}.0")
    }
}

fn base_units(value: f64, decimals: usize) -> String {
    let text = format!("{value}");
    let (int_part, frac) = text.split_once('.').unwrap_or((text.as_str(), ""));
    let mut frac = frac.to_string();
    frac.truncate(decimals);
    while frac.len() < decimals {
        frac.push('0');
    }
    let trimmed = format!("{int_part}{frac}").trim_start_matches('0').to_string();
    if trimmed.is_empty() { "0".into() } else { trimmed }
}

pub fn fill(template: &str, pairs: &[(&str, String)]) -> String {
    let mut out = template.to_string();
    for (key, value) in pairs {
        out = out.replace(&format!("{{{key}}}"), value);
    }
    out
}

pub async fn default_text(ctx: &Ctx, key: &str) -> String {
    let default =
        default_bot_text(&ctx.app.i18n, key, None).unwrap_or_else(|| tr(&format!("balance.{key}"), &[]));
    get_bot_text(&ctx.app.db, key, &default, None).await
}

fn hide_keyboard() -> tl::enums::ReplyMarkup {
    tl::enums::ReplyMarkup::ReplyKeyboardHide(tl::types::ReplyKeyboardHide { selective: false })
}

fn deposit_limit_pairs(min: i64, max: i64) -> Vec<(&'static str, String)> {
    vec![
        ("min", group_digits(min)),
        ("max", group_digits(max)),
        ("min_amount", group_digits(min)),
        ("max_amount", group_digits(max)),
    ]
}

pub fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

pub fn value_as_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| number.as_f64().map(|f| f as i64)),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

pub async fn remember_balance_flow_message(ctx: &Ctx, user_id: i64, message_id: i64) {
    set_data(ctx, user_id, BALANCE_FLOW_MSG_STEP, message_id).await;
}

pub async fn balance_flow_cancel(ctx: &Ctx) -> InlineRows {
    balance_flow_cancel_rows(ctx).await
}

async fn cancel_direct_pay_if_active(ctx: &Ctx, user_id: i64) {
    if is_truthy(&get_data(ctx, user_id, DIRECT_PAY_ACTIVE_KEY).await) {
        direct_pay_service::cancel_direct_pay_and_notify(ctx, user_id).await;
        clear_user(ctx, user_id).await;
    }
}

pub async fn manual_card_line(ctx: &Ctx, settings: Option<&Settings>) -> String {
    let cards = cards_repo::get_all_cards(&ctx.app.db).await.unwrap_or_default();
    if settings.is_some_and(|s| s.flag("manual_card_random_mode"))
        && let Some(card) = cards.choose(&mut rand::rng())
    {
        return format!("`{}`\n👤  {}", card.number, card.name);
    }
    match cards.iter().find(|card| card.active.unwrap_or(false)) {
        Some(card) => format!("`{}`\n👤  {}", card.number, card.name),
        None => static_text(texts::NO_CARD_REGISTERED).to_string(),
    }
}

pub async fn manual_card_amount_pairs(
    ctx: &Ctx,
    amount_toman: i64,
    settings: Option<&Settings>,
) -> Vec<(&'static str, String)> {
    let mut pairs = deposit_limit_pairs(
        settings_value(settings, "manual_deposit_min"),
        settings_value(settings, "manual_deposit_max"),
    );
    pairs.push(("amount", group_digits(amount_toman)));
    pairs.push(("amount_toman", group_digits(amount_toman)));
    pairs.push(("amount_rial", group_digits(amount_toman * 10)));
    pairs.push(("card_line", manual_card_line(ctx, settings).await));
    pairs
}

pub async fn balance_intro(ctx: &Ctx, user_id: i64) -> Option<(String, InlineRows)> {
    let lang = user_lang(ctx, user_id).await;
    let user = user_repo::read_user(&ctx.app.db, user_id).await.ok().flatten();
    let settings = settings_repo::get_settings(&ctx.app.db).await?;
    let safe = user.and_then(|u| u.safe_mode).unwrap_or(false);
    let default =
        pgb_domain::texts::default_bot_text(&ctx.app.i18n, "add_balance_intro", None).unwrap_or_default();
    let intro = get_bot_text(&ctx.app.db, "add_balance_intro", &default, Some(lang)).await;
    let buttons = create_inline_cartbcard(ctx, safe, &settings, Some(user_id)).await;
    Some((intro, buttons))
}

pub async fn return_to_balance_menu_callback(ctx: &Ctx, event: &CallbackEvent) -> HandlerResult {
    let user_id = event.sender_id();
    if super::resume_direct_pay_callback(event).await? {
        return Ok(());
    }
    clear_user(ctx, user_id).await;
    let Some((intro, buttons)) = balance_intro(ctx, user_id).await else {
        return Ok(());
    };
    if event
        .edit(intro.clone())
        .buttons(buttons.clone())
        .send()
        .await
        .is_ok()
    {
        remember_balance_flow_message(ctx, user_id, i64::from(event.message_id())).await;
    } else {
        event.respond(intro).buttons(buttons).send().await?;
    }
    set_step(ctx, user_id, STEP_CART_B_CART).await;
    Ok(())
}

async fn return_to_balance_menu_message(ctx: &Ctx, event: &MessageEvent) -> HandlerResult {
    let user_id = event.sender_id();
    if super::resume_direct_pay_message(event).await? {
        return Ok(());
    }
    clear_user(ctx, user_id).await;
    let Some((intro, buttons)) = balance_intro(ctx, user_id).await else {
        return Ok(());
    };
    event.respond(intro).buttons(buttons).send().await?;
    set_step(ctx, user_id, STEP_CART_B_CART).await;
    Ok(())
}

pub async fn return_to_home_menu(ctx: &Ctx, event: &CallbackEvent) -> HandlerResult {
    let user_id = event.sender_id();
    direct_pay_service::cancel_direct_pay_and_notify(ctx, user_id).await;
    clear_user(ctx, user_id).await;
    let _ = event.delete().await;
    event
        .respond(static_text(texts::RETURN_HOME_TEXT))
        .buttons(bhome_buttons(ctx, user_id).await?)
        .send()
        .await?;
    set_step(ctx, user_id, STEP_HOME).await;
    Ok(())
}

async fn respond_after_clearing_keyboard(
    event: &MessageEvent,
    body: &str,
    buttons: impl IntoMarkup,
) -> anyhow::Result<SentMessage> {
    if let Ok(clear) = event.respond("⏳").buttons(hide_keyboard()).send().await {
        let _ = clear.delete().await;
    }
    Ok(event.respond(body).buttons(buttons).send().await?)
}

pub(super) async fn respond_deposit_range_error(
    ctx: &Ctx,
    event: &MessageEvent,
    text_key: &str,
    min: i64,
    max: i64,
) -> HandlerResult {
    let template = default_text(ctx, text_key).await;
    event
        .respond(fill(&template, &deposit_limit_pairs(min, max)))
        .buttons(keyboards::balance_amount_error_rows(ctx).await)
        .send()
        .await?;
    Ok(())
}

pub(super) async fn respond_deposit_numeric_error(
    ctx: &Ctx,
    event: &MessageEvent,
    text_key: &str,
) -> HandlerResult {
    let body = default_text(ctx, text_key).await;
    event
        .respond(body)
        .buttons(keyboards::balance_amount_error_rows(ctx).await)
        .send()
        .await?;
    Ok(())
}

pub async fn manual_card_send_channel_info(
    ctx: &Ctx,
    event: &MessageEvent,
    amount_toman: i64,
) -> HandlerResult {
    let user_id = event.sender_id();
    let settings = settings_repo::get_settings(&ctx.app.db).await;
    let pairs = manual_card_amount_pairs(ctx, amount_toman, settings.as_deref()).await;
    let body = fill(&default_text(ctx, "manual_card_info").await, &pairs);
    let buttons = keyboards::manual_card_channel_info_rows(ctx).await;

    let flow_value = get_data(ctx, user_id, BALANCE_FLOW_MSG_STEP).await;
    match value_as_i64(&flow_value).filter(|id| *id != 0) {
        Some(flow_id) => {
            SentMessage::new(ctx.tg.clone(), event.chat_id(), Some(flow_id as i32))
                .edit(body)
                .buttons(buttons)
                .send()
                .await?;
            remember_balance_flow_message(ctx, user_id, flow_id).await;
            if i64::from(event.id()) != flow_id {
                let _ = event.delete().await;
            }
        }
        None => {
            let sent = event.respond(body).buttons(buttons).send().await?;
            if let Some(id) = sent.id {
                remember_balance_flow_message(ctx, user_id, i64::from(id)).await;
            }
        }
    }
    Ok(())
}

async fn reserve_crypto_amount(
    ctx: &Ctx,
    order: i64,
    user_id: i64,
    arz: &str,
    rate: i64,
    amount: i64,
) -> anyhow::Result<Option<f64>> {
    crypto_repo::create_pending_crypto_invoice(
        &ctx.app.db,
        order,
        user_id,
        arz,
        amount,
        now_secs(),
        move |reserved: HashSet<String>| async move { crypto_amount_with_tax(rate, amount, &reserved) },
        None,
    )
    .await
}

struct CryptoInvoice {
    wallet: String,
    amount: String,
    uri: String,
    open_url: Option<String>,
    qr_name: String,
    message: String,
    log: LogText,
}

fn crypto_wallet_type(currency: &str) -> &'static str {
    match currency {
        "trx" => "TRX",
        "usdt-trc20" => USDT_TRC20,
        "usdt-ton" => USDT_TON,
        "usdt-bep20" => USDT_BEP20,
        "ton" => "TON",
        "nano" => "NANO",
        _ => "POL",
    }
}

fn crypto_wallet_missing_text(currency: &str) -> &'static str {
    match currency {
        "trx" => static_text(texts::WALLET_NOT_FOUND_TRX),
        "usdt-trc20" => static_text(texts::WALLET_NOT_FOUND_USDT_TRC20),
        "usdt-ton" => static_text(texts::WALLET_NOT_FOUND_USDT_TON),
        "usdt-bep20" => static_text(texts::WALLET_NOT_FOUND_USDT_BEP20),
        "ton" => static_text(texts::WALLET_NOT_FOUND_TON),
        "nano" => static_text(texts::WALLET_NOT_FOUND_NANO),
        _ => static_text(texts::WALLET_NOT_FOUND_POL),
    }
}

async fn build_crypto_invoice(
    ctx: &Ctx,
    currency: &str,
    order: i64,
    user_id: i64,
    amount: i64,
    wallet_address: &str,
    settings: Option<&Settings>,
) -> anyhow::Result<Option<CryptoInvoice>> {
    let arz_usd = settings_value(settings, "arz_usd");
    let arz_rate = match currency {
        "trx" => settings_value(settings, "arz_trx"),
        "ton" => settings_value(settings, "arz_ton"),
        "pol" => settings_value(settings, "arz_pol"),
        "nano" => settings_value(settings, "arz_nano"),
        _ => arz_usd,
    };
    // The Nano rate can be cleared after the amount prompt opened: refuse instead of pricing at 0.
    if currency == "nano" && arz_rate <= 0 {
        return Ok(None);
    }
    let arz_name = match currency {
        "usdt-trc20" => USDT_TRC20,
        "usdt-ton" => USDT_TON,
        "usdt-bep20" => USDT_BEP20,
        other => other,
    };
    let Some(crypto_amount) = reserve_crypto_amount(ctx, order, user_id, arz_name, arz_rate, amount).await?
    else {
        return Ok(None);
    };
    let c = py_float(crypto_amount);
    let w = wallet_address.to_string();
    let amount_fmt = group_digits(amount);
    let usd_fmt = group_digits(arz_usd);
    let rate_fmt = group_digits(arz_rate);
    let (uri, open_url, qr_name, coin, network, log_key) = match currency {
        "trx" => (
            format!("tron:{w}?amount={c}"),
            None,
            format!("Tron_{order}.png"),
            "TRX",
            "TRC20",
            "admin_logs.crypto_invoice_trx",
        ),
        "usdt-trc20" => (
            format!("tron:{w}?amount={c}&token={USDT_TRC20_CONTRACT}"),
            None,
            format!("USDT_TRC20_{order}.png"),
            "USDT",
            "TRC20",
            "admin_logs.crypto_invoice_usdt",
        ),
        "usdt-ton" => (
            format!(
                "ton://transfer/{w}?jetton={USDT_TON_JETTON}&amount={}",
                (crypto_amount * 1_000_000.0).round() as i64
            ),
            Some(keyboards::tonkeeper_usdt_transfer_url(
                &w,
                crypto_amount,
                USDT_TON_JETTON,
            )),
            format!("USDT_TON_{order}.png"),
            "USDT",
            "TON",
            "admin_logs.crypto_invoice_usdt_ton",
        ),
        "usdt-bep20" => (
            format!(
                "ethereum:{USDT_BEP20_CONTRACT}@56/transfer?address={w}&uint256={}",
                base_units(crypto_amount, 18)
            ),
            None,
            format!("USDT_BEP20_{order}.png"),
            "USDT",
            "BEP20 (BSC)",
            "admin_logs.crypto_invoice_usdt_bep20",
        ),
        "ton" => (
            format!("ton://transfer/{w}?amount={}", (crypto_amount * 1e9) as i64),
            Some(keyboards::tonkeeper_transfer_url(&w, crypto_amount)),
            format!("TON_{order}.png"),
            "TON",
            "TON",
            "admin_logs.crypto_invoice_ton",
        ),
        "nano" => (
            format!("nano:{w}?amount={}", base_units(crypto_amount, 30)),
            None,
            format!("XNO_{order}.png"),
            "XNO",
            "Nano",
            "admin_logs.crypto_invoice_nano",
        ),
        _ => (
            format!("ethereum:{w}@137?value={}", base_units(crypto_amount, 18)),
            None,
            format!("POL_{order}.png"),
            "POL",
            "Polygon",
            "admin_logs.crypto_invoice_pol",
        ),
    };
    let log = LogText::t(
        log_key,
        &[
            ("user_id", &user_id),
            ("order_id", &order),
            ("amount", &amount_fmt),
            ("coin_amount", &c),
            ("network", &arz_name),
            ("usd_rate", &usd_fmt),
            ("coin_rate", &rate_fmt),
        ],
    );
    let message = fill(
        &default_text(ctx, "crypto_invoice").await,
        &[
            ("coin", coin.to_string()),
            ("network", network.to_string()),
            ("order_id", order.to_string()),
            ("amount", amount_fmt),
            ("coin_rate", rate_fmt),
            ("usd_rate", usd_fmt),
            ("crypto_amount", c.clone()),
            ("wallet", w.clone()),
            ("minutes", (CRYPTO_INVOICE_TTL_SECONDS / 60).to_string()),
        ],
    );
    Ok(Some(CryptoInvoice {
        wallet: w,
        amount: c,
        uri,
        open_url,
        qr_name,
        message,
        log,
    }))
}

async fn crypto_invoice_failed(ctx: &Ctx, event: &impl Respond, user_id: i64) -> HandlerResult {
    event
        .respond_with(static_text(texts::CRYPTO_INVOICE_CREATE_FAILED))
        .buttons(bhome_buttons(ctx, user_id).await?)
        .send()
        .await?;
    set_step(ctx, user_id, STEP_HOME).await;
    Ok(())
}

pub async fn create_crypto_invoice_from_amount(
    ctx: &Ctx,
    event: &(impl Respond + Sync),
    user_id: i64,
    currency: &str,
    amount: i64,
) -> HandlerResult {
    let currency = currency.trim().to_lowercase().replace('_', "-");
    if crypto_repo::count_pending_orders(&ctx.app.db, user_id).await >= PENDING_ORDER_LIMIT {
        event
            .respond_with(static_text(texts::PENDING_ORDERS_LIMIT))
            .buttons(bhome_buttons(ctx, user_id).await?)
            .send()
            .await?;
        set_step(ctx, user_id, STEP_HOME).await;
        return Ok(());
    }
    let Some(order) = crypto_repo::allocate_order_id(&ctx.app.db, ORDER_ALLOCATE_ATTEMPTS).await else {
        return crypto_invoice_failed(ctx, event, user_id).await;
    };
    let Some(wallet) = wallets_repo::get_wallet_by_type(&ctx.app.db, crypto_wallet_type(&currency)).await
    else {
        event
            .respond_with(crypto_wallet_missing_text(&currency))
            .send()
            .await?;
        set_step(ctx, user_id, STEP_HOME).await;
        return Ok(());
    };
    let settings = settings_repo::get_settings(&ctx.app.db).await;
    let Some(invoice) = build_crypto_invoice(
        ctx,
        &currency,
        order,
        user_id,
        amount,
        &wallet.address,
        settings.as_deref(),
    )
    .await?
    else {
        return crypto_invoice_failed(ctx, event, user_id).await;
    };

    let qr = create_qr_code(&invoice.uri)?;
    let qr_file = FileSource::Bytes {
        name: Some(invoice.qr_name.clone()),
        data: Arc::new(qr),
    };
    event
        .respond_with("⏳")
        .buttons(bhome_buttons(ctx, user_id).await?)
        .send()
        .await?;
    let buttons = keyboards::crypto_copy_markup(
        &invoice.amount,
        &invoice.wallet,
        invoice.open_url.as_deref().map(|url| (url, "")),
    );
    // An edited text can outgrow a photo caption; the QR code then goes on its own.
    let sent = if invoice.message.chars().count() <= TELEGRAM_CAPTION_LIMIT {
        event
            .respond_with(&invoice.message)
            .file(qr_file)
            .buttons(buttons)
            .send()
            .await?
    } else {
        event.respond_with("").file(qr_file).send().await?;
        event
            .respond_with(&invoice.message)
            .buttons(buttons)
            .send()
            .await?
    };
    if let Some(msg_id) = sent.id {
        crypto_repo::set_order_msg_id(&ctx.app.db, order, i64::from(msg_id)).await;
    }
    if let Err(err) = direct_pay_service::link_crypto_order(ctx, user_id, order).await {
        tracing::warn!("direct_pay link_crypto_order({user_id}): {err}");
    }
    ctx.enqueue_log_text(log_type::CRYPTO, invoice.log).await;
    set_step(ctx, user_id, STEP_HOME).await;
    Ok(())
}

async fn menu_add_balance_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    if is_keyboard_config_step(get_step(event.ctx(), event.sender_id()).await.as_deref()) {
        return false;
    }
    let msg = event.raw_text().to_string();
    if msg.is_empty() {
        return false;
    }
    let param = parse_start_param(&msg);
    msg == CHARGE_COMMAND
        || param.is_some_and(|p| p.eq_ignore_ascii_case("charge"))
        || is_menu_button(&event.ctx().app.db, "bt.menu_add_balance", &msg).await
}

async fn menu_add_balance_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    cancel_direct_pay_if_active(&ctx, user_id).await;
    let user = user_repo::read_user(&ctx.app.db, user_id).await.ok().flatten();
    let settings = settings_repo::get_settings(&ctx.app.db).await;
    let Some(settings) = settings else {
        return Ok(());
    };
    let lang = user_lang(&ctx, user_id).await;
    let default = default_text(&ctx, "add_balance_intro").await;
    let intro = get_bot_text(&ctx.app.db, "add_balance_intro", &default, Some(lang)).await;
    let safe = user.and_then(|u| u.safe_mode).unwrap_or(false);
    let buttons = create_inline_cartbcard(&ctx, safe, &settings, Some(user_id)).await;
    let sent = respond_after_clearing_keyboard(&event, &intro, buttons).await?;
    if let Some(id) = sent.id {
        remember_balance_flow_message(&ctx, user_id, i64::from(id)).await;
    }
    set_step(&ctx, user_id, STEP_CART_B_CART).await;
    stop_propagation()
}

pub(super) async fn step_matches(event: &MessageEvent, step: &str) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    get_step(event.ctx(), event.sender_id()).await.as_deref() == Some(step)
}

pub(super) fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit())
}

async fn manual_card_amount_filter(event: MessageEvent) -> bool {
    if !step_matches(&event, STEP_CART_B_CART_AMOUNT).await {
        return false;
    }
    let msg = event.raw_text().to_string();
    !msg.is_empty() && !is_nav_command(&msg)
}

async fn manual_card_amount_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let msg = event.raw_text().to_string();
    if is_digits(&msg) {
        let amount = msg.parse::<i64>().unwrap_or(i64::MAX);
        let settings = settings_repo::get_settings(&ctx.app.db).await;
        let min = settings_value(settings.as_deref(), "manual_deposit_min");
        let max = settings_value(settings.as_deref(), "manual_deposit_max");
        if amount < min || amount > max {
            respond_deposit_range_error(&ctx, &event, "manual_card_amount_range_error", min, max).await?;
            return stop_propagation();
        }
        set_data(&ctx, user_id, "mablagh", amount).await;
        manual_card_send_channel_info(&ctx, &event, amount).await?;
        set_step(&ctx, user_id, STEP_CART_B_CART2).await;
        return stop_propagation();
    }
    respond_deposit_numeric_error(&ctx, &event, "manual_card_numeric_error").await?;
    stop_propagation()
}

async fn legacy_cancel_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    let step = get_step(event.ctx(), event.sender_id()).await;
    if !step
        .as_deref()
        .is_some_and(|s| BALANCE_FLOW_CANCEL_STEPS.contains(&s))
    {
        return false;
    }
    is_legacy_cancel(event.raw_text().trim())
}

async fn legacy_cancel_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    return_to_balance_menu_message(&ctx, &event).await?;
    stop_propagation()
}

async fn auto_card_amount_filter(event: MessageEvent) -> bool {
    if !step_matches(&event, STEP_AUTO_CARD_2).await {
        return false;
    }
    let msg = event.raw_text().to_string();
    !msg.is_empty() && !is_nav_command(&msg)
}

async fn auto_card_amount_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let msg = event.raw_text().to_string();
    if !is_digits(&msg) {
        respond_deposit_numeric_error(&ctx, &event, "auto_card_numeric_error").await?;
        return stop_propagation();
    }
    let settings = settings_repo::get_settings(&ctx.app.db).await;
    let amount = msg.parse::<i64>().unwrap_or(i64::MAX);
    let min = settings_value(settings.as_deref(), "auto_deposit_min");
    let max = settings_value(settings.as_deref(), "auto_deposit_max");
    if amount < min || amount > max {
        respond_deposit_range_error(&ctx, &event, "auto_card_amount_range_error", min, max).await?;
        return stop_propagation();
    }
    let Some(settings) = settings else {
        return stop_propagation();
    };
    send_auto_card_invoice(&ctx, &event, user_id, amount, &settings).await?;
    stop_propagation()
}

pub async fn send_auto_card_invoice(
    ctx: &Ctx,
    event: &(impl Respond + Sync),
    user_id: i64,
    amount: i64,
    settings: &Settings,
) -> HandlerResult {
    let created = create_auto_card_invoice(ctx, user_id, amount).await?;
    if let Some(created) = created {
        let body = fill(
            static_text(texts::AUTO_CARD_INVOICE_TEMPLATE),
            &[
                ("order", created.order_id.to_string()),
                ("rials", group_digits(created.amount_rial)),
                ("card_num", settings_text(Some(settings), "cart_num")),
                ("card_name", settings_text(Some(settings), "cart_name")),
            ],
        );
        let invoice = event
            .respond_with(&body)
            .buttons(bhome_buttons(ctx, user_id).await?)
            .html()
            .send()
            .await?;
        if let Some(msg_id) = invoice.id {
            let _ = auto_card_repo::update(
                &ctx.app.db,
                created.order_id,
                vec![("msg_id", i64::from(msg_id).into())],
            )
            .await;
        }
    } else {
        event
            .respond_with(static_text(texts::AUTO_CARD_INVOICE_CREATE_FAILED))
            .buttons(bhome_buttons(ctx, user_id).await?)
            .send()
            .await?;
    }
    set_step(ctx, user_id, STEP_HOME).await;
    Ok(())
}

async fn crypto_amount_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    let step = get_step(event.ctx(), event.sender_id()).await;
    if !step
        .as_deref()
        .is_some_and(|s| CRYPTO_STEP_CURRENCIES.iter().any(|(known, _)| *known == s))
    {
        return false;
    }
    let msg = event.raw_text().to_string();
    !msg.is_empty() && !is_nav_command(&msg)
}

async fn crypto_amount_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let step = get_step(&ctx, user_id).await.unwrap_or_default();
    let Some((_, currency)) = CRYPTO_STEP_CURRENCIES.iter().find(|(known, _)| *known == step) else {
        return stop_propagation();
    };
    let msg = event.raw_text().to_string();
    if is_digits(&msg) {
        let amount = msg.parse::<i64>().unwrap_or(i64::MAX);
        let settings = settings_repo::get_settings(&ctx.app.db).await;
        let min = settings_value(settings.as_deref(), "crypto_deposit_min");
        let max = settings_value(settings.as_deref(), "crypto_deposit_max");
        if amount < min || amount > max {
            respond_deposit_range_error(&ctx, &event, "crypto_amount_range_error", min, max).await?;
            return stop_propagation();
        }
        create_crypto_invoice_from_amount(&ctx, &event, user_id, currency, amount).await?;
        return stop_propagation();
    }
    respond_deposit_numeric_error(&ctx, &event, "crypto_numeric_error").await?;
    stop_propagation()
}

fn is_legacy_cancel(msg: &str) -> bool {
    msg == "🏠" || is_text("home.back_button", msg)
}

pub(super) fn is_nav_command(msg: &str) -> bool {
    let lowered = msg.to_lowercase();
    let trimmed = lowered.trim();
    NAV_COMMAND_PREFIXES
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
        || is_legacy_cancel(msg.trim())
}

async fn stars_amount_filter(event: MessageEvent) -> bool {
    if !step_matches(&event, STEP_STARS_2).await {
        return false;
    }
    let msg = event.raw_text().to_string();
    !msg.is_empty() && !is_nav_command(&msg)
}

async fn stars_amount_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let msg = event.raw_text().to_string();
    if is_digits(&msg) {
        let amount = msg.parse::<i64>().unwrap_or(i64::MAX);
        let settings = settings_repo::get_settings(&ctx.app.db).await;
        let min = settings_value(settings.as_deref(), "crypto_deposit_min");
        let max = settings_value(settings.as_deref(), "crypto_deposit_max");
        if amount < min || amount > max {
            respond_deposit_range_error(&ctx, &event, "stars_amount_range_error", min, max).await?;
            return stop_propagation();
        }
        event
            .respond("⏳")
            .buttons(bhome_buttons(&ctx, user_id).await?)
            .send()
            .await?;
        send_star_invoice(&ctx, user_id, amount).await?;
        set_step(&ctx, user_id, STEP_HOME).await;
        return stop_propagation();
    }
    respond_deposit_numeric_error(&ctx, &event, "stars_numeric_error").await?;
    stop_propagation()
}

async fn phone_verify_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() || event.contact().is_none() {
        return false;
    }
    get_step(event.ctx(), event.sender_id()).await.as_deref() == Some(STEP_CONF_NUMBER)
}

async fn phone_verify_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let Some(contact) = event.contact() else {
        return stop_propagation();
    };
    let contact_user_id = contact.user_id;
    let phone = contact.phone_number.clone();
    let sender = event.get_sender().await?;
    let username = sender
        .as_ref()
        .and_then(|user| user.username.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| fa(texts::DEFAULT_USERNAME).to_string());
    let full_name = sender
        .as_ref()
        .map(|user| {
            format!(
                "{} {}",
                user.first_name.clone().unwrap_or_default(),
                user.last_name.clone().unwrap_or_default()
            )
            .trim()
            .to_string()
        })
        .unwrap_or_default();

    let phone_log = |key| {
        LogText::t(
            key,
            &[
                ("user_id", &user_id),
                ("name", &full_name),
                ("username", &username),
                ("phone", &phone),
            ],
        )
    };

    if contact_user_id != user_id {
        event
            .respond(static_text(texts::PHONE_VERIFY_WRONG_USER))
            .send()
            .await?;
        ctx.enqueue_log_markdown(log_type::OTHER, phone_log("admin_logs.deposit_phone_rejected"))
            .await;
        return stop_propagation();
    }

    if phone.starts_with("+98") || phone.starts_with("98") {
        ctx.enqueue_log_markdown(log_type::OTHER, phone_log("admin_logs.deposit_phone_verified"))
            .await;
        let updated =
            user_repo::update_user(&ctx.app.db, user_id, vec![("number", phone.clone().into())]).await?;
        if updated {
            event
                .respond(static_text(texts::PHONE_VERIFY_SUCCESS))
                .buttons(bhome_buttons(&ctx, user_id).await?)
                .send()
                .await?;
            set_step(&ctx, user_id, STEP_START).await;
        } else {
            event
                .respond(static_text(texts::PHONE_VERIFY_UPDATE_ERROR))
                .send()
                .await?;
            ctx.enqueue_log_markdown(log_type::OTHER, phone_log("admin_logs.deposit_phone_failed"))
                .await;
        }
    } else {
        event
            .respond(static_text(texts::PHONE_VERIFY_INVALID_PREFIX))
            .send()
            .await?;
        ctx.enqueue_log_markdown(log_type::OTHER, phone_log("admin_logs.deposit_phone_rejected"))
            .await;
    }
    stop_propagation()
}

pub fn register(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_message(
        MessageFilter::new().incoming().func(phone_verify_filter),
        bot_is_offline::<MessageEvent, _, _>(phone_verify_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(menu_add_balance_filter),
        bot_is_offline::<MessageEvent, _, _>(menu_add_balance_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(manual_card_amount_filter),
        bot_is_offline::<MessageEvent, _, _>(manual_card_amount_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(legacy_cancel_filter),
        bot_is_offline::<MessageEvent, _, _>(legacy_cancel_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(auto_card_amount_filter),
        bot_is_offline::<MessageEvent, _, _>(auto_card_amount_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(crypto_amount_filter),
        bot_is_offline::<MessageEvent, _, _>(crypto_amount_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(stars_amount_filter),
        bot_is_offline::<MessageEvent, _, _>(stars_amount_handler),
    )?;
    Ok(())
}
