use crate::keyboards::registry::static_text;
use pgb_core::i18n::tr;
use pgb_domain::models::IrGatewayPayment;
use pgb_domain::repo::ir_gateway_payments::{self, OPEN_STATUSES};
use pgb_domain::repo::settings as settings_repo;
use pgb_services::Ctx;
use pgb_services::billing::direct_pay as direct_pay_service;
use pgb_services::billing::direct_pay_flow;
use pgb_services::billing::user_state::{clear_user, get_data, set_data, set_step};
use pgb_services::payments::ir_gateways::{self, GatewayError, Provider};
use pgb_services::payments::support::log_type;

use crate::framework::{
    CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation,
};
use crate::keyboards::balance::balance_flow_cancel_rows;
use crate::keyboards::home::bhome_buttons;
use crate::keyboards::{InlineButton, InlineRows};
use crate::plugins::PluginContext;
use crate::plugins::user::balance::callbacks::require_balance_payment_step;
use crate::plugins::user::balance::messages::{
    balance_flow_cancel, fill, group_digits, is_digits, is_nav_command, is_truthy,
    remember_balance_flow_message, step_matches,
};
use crate::plugins::user::balance::states::*;
use crate::plugins::user::balance::texts;
use crate::shared::utils::maintenance::{block_if_bot_offline, bot_is_offline};
use crate::shared::utils::media::Respond;
use crate::shared::utils::rate_limit::{DEFAULT_DEBOUNCE_SECONDS, debounce_callback};

const NO_ACTION_DATA: &str = "no_action";
const DEPOSIT_SOURCE: &str = "bot";

fn payment_text(payment: &IrGatewayPayment) -> String {
    let title = ir_gateways::gateway_title(&payment.gateway);
    let mut lines = vec![
        tr("gateway_payment.link_created", &[("gateway", &title)]),
        "- -".to_string(),
        tr("gateway_payment.order_id", &[("id", &payment.order_id)]),
        tr(
            "tonpays.charge_amount",
            &[("amount", &group_digits(payment.amount))],
        ),
        tr(
            "tonpays.status",
            &[("status", &ir_gateways::status_label(&payment.status))],
        ),
    ];
    if payment.sandbox {
        lines.extend([String::new(), tr("gateway_payment.test_mode", &[])]);
    }
    if OPEN_STATUSES.contains(&payment.status.as_str()) {
        lines.extend([
            String::new(),
            tr("gateway_payment.pay_note", &[("gateway", &title)]),
            tr("gateway_payment.credit_note", &[]),
            tr("gateway_payment.link_lifetime", &[]),
        ]);
    } else if payment.status == "completed" {
        let ref_id = payment
            .ref_id
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or("—");
        lines.push(tr("gateway_payment.ref_id", &[("id", &ref_id)]));
    }
    lines.join("\n")
}

fn payment_buttons(payment: &IrGatewayPayment) -> InlineRows {
    if !OPEN_STATUSES.contains(&payment.status.as_str()) {
        return vec![vec![InlineButton::inline(
            format!("📌 {}", ir_gateways::status_label(&payment.status)),
            NO_ACTION_DATA,
        )]];
    }
    let mut rows: InlineRows = Vec::new();
    if let Some(url) = ir_gateways::payment_url(payment) {
        rows.push(vec![InlineButton::url(
            static_text("tonpays.pay_button"),
            url.as_str(),
        )]);
    }
    rows.push(vec![InlineButton::inline(
        static_text("tonpays.check_button"),
        format!("{CALLBACK_IR_GATEWAY_CHECK_PREFIX}{}", payment.id),
    )]);
    rows
}

async fn alert(event: &CallbackEvent, text: &str) -> HandlerResult {
    event.answer_alert(text).send().await?;
    Ok(())
}

async fn create_and_send(
    event: &impl Respond,
    ctx: &Ctx,
    user_id: i64,
    key: &str,
    amount: i64,
) -> HandlerResult {
    let payment = match ir_gateways::create_deposit(
        ctx,
        key,
        user_id,
        amount,
        DEPOSIT_SOURCE,
        log_type::CRYPTO,
    )
    .await
    {
        Ok(payment) => payment,
        Err(err) => match err.downcast_ref::<GatewayError>() {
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
        .respond_with(&payment_text(&payment))
        .buttons(payment_buttons(&payment))
        .html()
        .send()
        .await?;
    if let Some(message_id) = message.id {
        ir_gateway_payments::update(
            &ctx.app.db,
            payment.id,
            vec![("message_id", i64::from(message_id).into())],
        )
        .await?;
    }
    if is_truthy(&get_data(ctx, user_id, DIRECT_PAY_ACTIVE_KEY).await)
        || direct_pay_service::get_pending(ctx, user_id).await.is_some()
    {
        if let Err(err) = direct_pay_service::link_crypto_order(ctx, user_id, payment.id).await {
            tracing::warn!("direct_pay link_crypto_order({user_id}): {err}");
        }
        clear_user(ctx, user_id).await;
    }
    set_step(ctx, user_id, STEP_HOME).await;
    Ok(())
}

async fn ir_gateway_payment_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    if !require_balance_payment_step(&ctx, &event).await? {
        return Ok(());
    }
    let data = event.data_str();
    let key = data
        .strip_prefix(CALLBACK_IR_GATEWAY_PREFIX)
        .unwrap_or("")
        .to_string();
    let Some(settings) = settings_repo::get_settings(&ctx.app.db).await else {
        return stop_propagation();
    };
    let provider = match Provider::from_key(&key) {
        Some(provider) if ir_gateways::is_available_for(&ctx, &settings, &key, Some(user_id)) => provider,
        _ => {
            alert(&event, static_text(texts::PAYMENT_DISABLED_ALERT)).await?;
            return stop_propagation();
        }
    };
    let (min_amount, max_amount) = ir_gateways::deposit_limits(&settings, &key);
    if let Some(prefill) = direct_pay_flow::get_direct_pay_prefill_amount(&ctx, user_id).await {
        let amount = direct_pay_flow::clamp_deposit_amount(prefill, min_amount, max_amount);
        set_data(&ctx, user_id, "mablagh", amount).await;
        create_and_send(&event, &ctx, user_id, &key, amount).await?;
        return stop_propagation();
    }
    let body = fill(
        static_text(texts::IR_GATEWAY_AMOUNT_PROMPT_TEMPLATE),
        &[
            ("emoji", provider.emoji().to_string()),
            ("min", group_digits(min_amount)),
            ("max", group_digits(max_amount)),
        ],
    );
    event
        .edit(body)
        .buttons(balance_flow_cancel(&ctx).await)
        .send()
        .await?;
    remember_balance_flow_message(&ctx, user_id, i64::from(event.message_id())).await;
    set_data(&ctx, user_id, IR_GATEWAY_KEY_DATA, key.as_str()).await;
    set_step(&ctx, user_id, STEP_IR_GATEWAY_2).await;
    stop_propagation()
}

async fn ir_gateway_amount_filter(event: MessageEvent) -> bool {
    if !step_matches(&event, STEP_IR_GATEWAY_2).await {
        return false;
    }
    let msg = event.raw_text().to_string();
    !msg.is_empty() && !is_nav_command(&msg)
}

async fn ir_gateway_amount_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let msg = event.raw_text().replace(',', "").trim().to_string();
    if !is_digits(&msg) {
        event
            .respond(static_text(texts::IR_GATEWAY_AMOUNT_NUMERIC_ERROR))
            .buttons(balance_flow_cancel_rows(&ctx).await)
            .send()
            .await?;
        return stop_propagation();
    }
    let key_value = get_data(&ctx, user_id, IR_GATEWAY_KEY_DATA).await;
    let key = key_value.as_str().unwrap_or("").to_string();
    if Provider::from_key(&key).is_none() {
        set_step(&ctx, user_id, STEP_HOME).await;
        event
            .respond(static_text(texts::PAYMENT_DISABLED_ALERT))
            .send()
            .await?;
        return stop_propagation();
    }
    let amount = msg.parse::<i64>().unwrap_or(i64::MAX);
    create_and_send(&event, &ctx, user_id, &key, amount).await?;
    stop_propagation()
}

async fn ir_gateway_check_callback(event: CallbackEvent) -> HandlerResult {
    if block_if_bot_offline(&event).await {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let data = event.data_str();
    let Ok(local_id) = data
        .strip_prefix(CALLBACK_IR_GATEWAY_CHECK_PREFIX)
        .unwrap_or("")
        .parse::<i64>()
    else {
        return stop_propagation();
    };
    let Some(payment) = ir_gateway_payments::get_for_user(&ctx.app.db, local_id, event.sender_id()).await?
    else {
        alert(&event, static_text(texts::IR_GATEWAY_PAYMENT_NOT_FOUND_ALERT)).await?;
        return stop_propagation();
    };
    let payment = match ir_gateways::verify_payment(&ctx, payment, false).await {
        Ok(payment) => payment,
        Err(err) => match err.downcast_ref::<GatewayError>() {
            Some(refused) => {
                alert(&event, &refused.message).await?;
                return stop_propagation();
            }
            None => return Err(err),
        },
    };
    let text = if payment.status == "completed" {
        static_text(texts::IR_GATEWAY_PAID_ALERT).to_string()
    } else if OPEN_STATUSES.contains(&payment.status.as_str()) {
        static_text(texts::IR_GATEWAY_PENDING_ALERT).to_string()
    } else {
        format!(
            "{}{}",
            static_text(texts::IR_GATEWAY_STATUS_ALERT_PREFIX),
            ir_gateways::status_label(&payment.status)
        )
    };
    alert(&event, &text).await?;
    let _ = event
        .edit(payment_text(&payment))
        .buttons(payment_buttons(&payment))
        .html()
        .send()
        .await;
    stop_propagation()
}

pub fn register(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_callback(
        CallbackFilter::new().pattern(&format!("^{CALLBACK_IR_GATEWAY_PREFIX}")),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, ir_gateway_payment_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern(&format!("^{CALLBACK_IR_GATEWAY_CHECK_PREFIX}")),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, ir_gateway_check_callback),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(ir_gateway_amount_filter),
        bot_is_offline::<MessageEvent, _, _>(ir_gateway_amount_handler),
    )?;
    Ok(())
}
