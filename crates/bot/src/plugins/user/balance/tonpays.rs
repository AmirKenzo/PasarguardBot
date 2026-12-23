use crate::keyboards::registry::static_text;
use pgb_core::i18n::tr;
use pgb_domain::models::TonPaysInvoice;
use pgb_domain::repo::settings as settings_repo;
use pgb_domain::repo::tonpays_invoices::{self, OPEN_STATUSES};
use pgb_services::Ctx;
use pgb_services::billing::direct_pay as direct_pay_service;
use pgb_services::billing::user_state::{clear_user, get_data, set_data, set_step};
use pgb_services::payments::support::log_type;
use pgb_services::payments::tonpays::{
    self, MODE_CUSTOM, TonPaysError, deposit_limits, is_ready, status_label,
};

use crate::framework::{
    CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation,
};
use crate::keyboards::balance::balance_flow_cancel_rows;
use crate::keyboards::home::bhome_buttons;
use crate::keyboards::{InlineButton, InlineRows};
use crate::plugins::PluginContext;
use crate::plugins::user::balance::callbacks::require_balance_payment_step;
use crate::plugins::user::balance::messages::{
    balance_flow_cancel, group_digits, is_digits, is_nav_command, is_truthy, remember_balance_flow_message,
    step_matches, value_as_i64,
};
use crate::plugins::user::balance::states::*;
use crate::plugins::user::balance::texts;
use crate::shared::utils::maintenance::block_if_bot_offline;
use crate::shared::utils::media::Respond;
use crate::shared::utils::rate_limit::{DEFAULT_DEBOUNCE_SECONDS, debounce_callback};

const NO_ACTION_DATA: &str = "no_action";
const DEPOSIT_SOURCE: &str = "bot";

fn invoice_text(invoice: &TonPaysInvoice) -> String {
    let final_amount = invoice
        .final_amount
        .filter(|value| *value != 0)
        .unwrap_or(invoice.amount);
    let rial = group_digits(final_amount * 10);
    let toman = group_digits(final_amount);
    let mut lines = vec![
        tr("tonpays.invoice_created", &[]),
        "- -".to_string(),
        tr(
            "tonpays.invoice_number",
            &[("number", &invoice.invoice_id.as_deref().unwrap_or("None"))],
        ),
        tr(
            "tonpays.charge_amount",
            &[("amount", &group_digits(invoice.amount))],
        ),
        tr("tonpays.payable", &[]),
        tr("tonpays.rial_line", &[("amount", &rial)]),
        tr("tonpays.toman_line", &[("amount", &toman)]),
        tr("tonpays.status", &[("status", &status_label(&invoice.status))]),
        String::new(),
        tr("tonpays.exact_amount", &[("rial", &rial), ("toman", &toman)]),
        tr("tonpays.bank_note", &[]),
    ];
    if invoice.mode == MODE_CUSTOM {
        lines.extend([
            String::new(),
            tr("tonpays.card_number_label", &[]),
            format!("<code>{}</code>", invoice.card_number.as_deref().unwrap_or("—")),
            tr(
                "tonpays.card_name",
                &[("name", &invoice.card_name.as_deref().unwrap_or("—"))],
            ),
            String::new(),
            tr("tonpays.receipt_note", &[]),
        ]);
    } else {
        lines.extend([String::new(), tr("tonpays.pay_note", &[])]);
    }
    lines.push(tr("tonpays.credit_note", &[]));
    lines.join("\n")
}

fn invoice_buttons(invoice: &TonPaysInvoice) -> InlineRows {
    if !OPEN_STATUSES.contains(&invoice.status.as_str()) {
        return vec![vec![InlineButton::inline(
            format!("📌 {}", status_label(&invoice.status)),
            NO_ACTION_DATA,
        )]];
    }
    let mut rows: InlineRows = Vec::new();
    if invoice.mode == MODE_CUSTOM {
        if !invoice.receipt_sent {
            rows.push(vec![InlineButton::inline(
                static_text("tonpays.receipt_button"),
                format!("{CALLBACK_TONPAYS_RECEIPT_PREFIX}{}", invoice.id),
            )]);
        }
        rows.push(vec![InlineButton::inline(
            static_text("tonpays.change_card_button"),
            format!("{CALLBACK_TONPAYS_CARD_PREFIX}{}", invoice.id),
        )]);
    } else if let Some(url) = invoice.invoice_url.as_deref().filter(|url| !url.is_empty()) {
        rows.push(vec![InlineButton::url(static_text("tonpays.pay_button"), url)]);
    }
    rows.push(vec![InlineButton::inline(
        static_text("tonpays.check_button"),
        format!("{CALLBACK_TONPAYS_CHECK_PREFIX}{}", invoice.id),
    )]);
    rows
}

async fn alert(event: &CallbackEvent, text: &str) -> HandlerResult {
    event.answer_alert(text).send().await?;
    Ok(())
}

async fn edit_invoice_message(event: &CallbackEvent, invoice: &TonPaysInvoice) {
    let _ = event
        .edit(invoice_text(invoice))
        .buttons(invoice_buttons(invoice))
        .html()
        .send()
        .await;
}

async fn prefill_amount(ctx: &Ctx, user_id: i64) -> Option<i64> {
    if !is_truthy(&get_data(ctx, user_id, DIRECT_PAY_ACTIVE_KEY).await) {
        return None;
    }
    value_as_i64(&get_data(ctx, user_id, "mablagh").await)
}

async fn create_and_send(event: &impl Respond, ctx: &Ctx, user_id: i64, amount: i64) -> HandlerResult {
    let invoice = match tonpays::create_deposit(ctx, user_id, amount, DEPOSIT_SOURCE, log_type::CRYPTO).await
    {
        Ok(invoice) => invoice,
        Err(err) => match err.downcast_ref::<TonPaysError>() {
            Some(refused) => {
                event
                    .respond_with(&format!("❌ {}", refused.message))
                    .buttons(balance_flow_cancel_rows(ctx).await)
                    .send()
                    .await?;
                return Ok(());
            }
            None => return Err(err),
        },
    };
    event
        .respond_with("⏳")
        .buttons(bhome_buttons(ctx, user_id).await?)
        .send()
        .await?;
    let message = event
        .respond_with(&invoice_text(&invoice))
        .buttons(invoice_buttons(&invoice))
        .html()
        .send()
        .await?;
    if let Some(message_id) = message.id {
        tonpays_invoices::update(
            &ctx.app.db,
            invoice.id,
            vec![("message_id", i64::from(message_id).into())],
        )
        .await?;
    }
    if is_truthy(&get_data(ctx, user_id, DIRECT_PAY_ACTIVE_KEY).await)
        || direct_pay_service::get_pending(ctx, user_id).await.is_some()
    {
        if let Err(err) = direct_pay_service::link_crypto_order(ctx, user_id, invoice.id).await {
            tracing::warn!("direct_pay link_crypto_order({user_id}): {err}");
        }
        clear_user(ctx, user_id).await;
    }
    set_step(ctx, user_id, STEP_HOME).await;
    Ok(())
}

async fn owned_invoice(
    ctx: &Ctx,
    event: &CallbackEvent,
    prefix: &str,
) -> anyhow::Result<Option<TonPaysInvoice>> {
    let data = event.data_str();
    let Ok(local_id) = data.strip_prefix(prefix).unwrap_or("").parse::<i64>() else {
        return Ok(None);
    };
    let invoice = tonpays_invoices::get_for_user(&ctx.app.db, local_id, event.sender_id()).await?;
    if invoice.is_none() {
        alert(event, static_text(texts::TONPAYS_INVOICE_NOT_FOUND_ALERT)).await?;
    }
    Ok(invoice)
}

async fn tonpays_payment_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    if !require_balance_payment_step(&ctx, &event).await? {
        return Ok(());
    }
    let Some(settings) = settings_repo::get_settings(&ctx.app.db).await else {
        return stop_propagation();
    };
    if !is_ready(&settings) {
        alert(&event, static_text(texts::PAYMENT_DISABLED_ALERT)).await?;
        return stop_propagation();
    }
    let (min_amount, max_amount) = deposit_limits(&settings);
    if let Some(prefill) = prefill_amount(&ctx, user_id).await {
        let amount = prefill.max(min_amount).min(max_amount);
        set_data(&ctx, user_id, "mablagh", amount).await;
        create_and_send(&event, &ctx, user_id, amount).await?;
        return stop_propagation();
    }
    let body = static_text(texts::TONPAYS_AMOUNT_PROMPT_TEMPLATE)
        .replace("{min}", &group_digits(min_amount))
        .replace("{max}", &group_digits(max_amount));
    event
        .edit(body)
        .buttons(balance_flow_cancel(&ctx).await)
        .send()
        .await?;
    remember_balance_flow_message(&ctx, user_id, i64::from(event.message_id())).await;
    set_step(&ctx, user_id, STEP_TONPAYS_2).await;
    stop_propagation()
}

async fn tonpays_amount_filter(event: MessageEvent) -> bool {
    if !step_matches(&event, STEP_TONPAYS_2).await {
        return false;
    }
    let msg = event.raw_text().to_string();
    !msg.is_empty() && !is_nav_command(&msg)
}

async fn tonpays_amount_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let msg = event.raw_text().replace(',', "").trim().to_string();
    if !is_digits(&msg) {
        event
            .respond(static_text(texts::TONPAYS_AMOUNT_NUMERIC_ERROR))
            .buttons(balance_flow_cancel_rows(&ctx).await)
            .send()
            .await?;
        return stop_propagation();
    }
    let amount = msg.parse::<i64>().unwrap_or(i64::MAX);
    create_and_send(&event, &ctx, user_id, amount).await?;
    stop_propagation()
}

async fn tonpays_check_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let Some(invoice) = owned_invoice(&ctx, &event, CALLBACK_TONPAYS_CHECK_PREFIX).await? else {
        return stop_propagation();
    };
    let invoice = tonpays::refresh_invoice(&ctx, invoice).await?;
    if invoice.status == "completed" {
        alert(&event, static_text(texts::TONPAYS_PAID_ALERT)).await?;
    } else {
        alert(
            &event,
            &format!(
                "{}{}",
                static_text(texts::TONPAYS_STATUS_ALERT_PREFIX),
                status_label(&invoice.status)
            ),
        )
        .await?;
    }
    edit_invoice_message(&event, &invoice).await;
    stop_propagation()
}

async fn tonpays_card_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let Some(invoice) = owned_invoice(&ctx, &event, CALLBACK_TONPAYS_CARD_PREFIX).await? else {
        return stop_propagation();
    };
    let data = match tonpays::change_card(&ctx, &invoice).await {
        Ok(data) => data,
        Err(err) => match err.downcast_ref::<TonPaysError>() {
            Some(refused) => {
                alert(&event, &refused.message).await?;
                return stop_propagation();
            }
            None => return Err(err),
        },
    };
    if data.get("change_card_exhausted").is_some_and(is_truthy) {
        alert(&event, static_text(texts::TONPAYS_CARD_EXHAUSTED)).await?;
    } else {
        event
            .answer_text(static_text(texts::TONPAYS_CARD_CHANGED))
            .send()
            .await?;
    }
    let invoice = tonpays_invoices::get(&ctx.app.db, invoice.id)
        .await?
        .unwrap_or(invoice);
    edit_invoice_message(&event, &invoice).await;
    stop_propagation()
}

async fn tonpays_receipt_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let Some(invoice) = owned_invoice(&ctx, &event, CALLBACK_TONPAYS_RECEIPT_PREFIX).await? else {
        return stop_propagation();
    };
    if !OPEN_STATUSES.contains(&invoice.status.as_str()) {
        alert(
            &event,
            &format!(
                "{}{}",
                static_text(texts::TONPAYS_STATUS_ALERT_PREFIX),
                status_label(&invoice.status)
            ),
        )
        .await?;
        return stop_propagation();
    }
    set_data(&ctx, user_id, TONPAYS_RECEIPT_DATA_KEY, invoice.id).await;
    set_step(&ctx, user_id, STEP_TONPAYS_RECEIPT).await;
    event
        .respond(static_text(texts::TONPAYS_RECEIPT_PROMPT))
        .buttons(balance_flow_cancel_rows(&ctx).await)
        .send()
        .await?;
    stop_propagation()
}

async fn tonpays_receipt_filter(event: MessageEvent) -> bool {
    if !step_matches(&event, STEP_TONPAYS_RECEIPT).await {
        return false;
    }
    let msg = event.raw_text().to_string();
    msg.is_empty() || !is_nav_command(&msg)
}

async fn tonpays_receipt_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    if event.photo().is_none() {
        event
            .respond(static_text(texts::TONPAYS_RECEIPT_PHOTO_ERROR))
            .buttons(balance_flow_cancel_rows(&ctx).await)
            .send()
            .await?;
        return stop_propagation();
    }
    let local_id = value_as_i64(&get_data(&ctx, user_id, TONPAYS_RECEIPT_DATA_KEY).await).unwrap_or(0);
    let Some(invoice) = tonpays_invoices::get_for_user(&ctx.app.db, local_id, user_id).await? else {
        event
            .respond(static_text(texts::TONPAYS_INVOICE_NOT_FOUND))
            .send()
            .await?;
        set_step(&ctx, user_id, STEP_HOME).await;
        return stop_propagation();
    };
    let content = event.download_media().await?.unwrap_or_default();
    let filename = format!("receipt_{}.jpg", invoice.order_id);
    if let Err(err) = tonpays::submit_receipt(&ctx, invoice, &content, &filename, "image/jpeg").await {
        return match err.downcast_ref::<TonPaysError>() {
            Some(refused) => {
                event
                    .respond(format!("❌ {}", refused.message))
                    .buttons(balance_flow_cancel_rows(&ctx).await)
                    .send()
                    .await?;
                stop_propagation()
            }
            None => Err(err),
        };
    }
    clear_user(&ctx, user_id).await;
    set_step(&ctx, user_id, STEP_HOME).await;
    event
        .respond(static_text(texts::TONPAYS_RECEIPT_SENT))
        .buttons(bhome_buttons(&ctx, user_id).await?)
        .send()
        .await?;
    stop_propagation()
}

pub fn register(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_callback(
        CallbackFilter::new().data(CALLBACK_TONPAYS),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, tonpays_payment_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern(&format!("^{CALLBACK_TONPAYS_CHECK_PREFIX}")),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, tonpays_check_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern(&format!("^{CALLBACK_TONPAYS_CARD_PREFIX}")),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, tonpays_card_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern(&format!("^{CALLBACK_TONPAYS_RECEIPT_PREFIX}")),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, tonpays_receipt_callback),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(tonpays_amount_filter),
        crate::shared::utils::maintenance::bot_is_offline::<MessageEvent, _, _>(tonpays_amount_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(tonpays_receipt_filter),
        crate::shared::utils::maintenance::bot_is_offline::<MessageEvent, _, _>(tonpays_receipt_handler),
    )?;
    Ok(())
}
