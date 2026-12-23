use grammers_tl_types as tl;
use pgb_core::i18n::tr;
use pgb_core::time::now_secs;
use pgb_domain::models::StarsTransaction;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::settings;
use pgb_domain::repo::stars_transactions::{self, STARS_INVOICE_TTL_SECONDS};
use pgb_services::Ctx;
use pgb_services::LogText;
use pgb_services::payments::support::{calculate_payment_bonus, log_type};

use crate::framework::{EventCommon, HandlerResult, RawEvent, RawFilter, SendBuilder, stop_propagation};
use crate::keyboards::markup::InlineButton;
use crate::plugins::PluginContext;

pub const MODULE_NAME: &str = "user.payment";
pub const MODULE_DESCRIPTION: &str = "Telegram Stars payment flow";

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_raw(
        RawFilter::new().types(|update| matches!(update, tl::enums::Update::BotPrecheckoutQuery(_))),
        precheckout,
    );
    plugin.on_raw(RawFilter::new().types(is_payment_sent_update), payment_received);
    Ok(())
}

fn is_payment_sent_update(update: &tl::enums::Update) -> bool {
    let tl::enums::Update::NewMessage(update) = update else {
        return false;
    };
    matches!(
        &update.message,
        tl::enums::Message::Service(service)
            if matches!(service.action, tl::enums::MessageAction::PaymentSentMe(_))
    )
}

fn stars_precheckout_ok(tx: Option<&StarsTransaction>, now: i64) -> bool {
    tx.is_some_and(|tx| tx.status == "pending" && tx.created_at + STARS_INVOICE_TTL_SECONDS > now)
}

fn stars_tx_id(payload: &str) -> Option<i64> {
    payload.strip_prefix("stars:")?.parse().ok()
}

async fn precheckout(event: RawEvent) -> HandlerResult {
    let tl::enums::Update::BotPrecheckoutQuery(query) = event.update() else {
        return Ok(());
    };
    let ctx = event.ctx().clone();
    let mut ok = false;
    if let Some(tx_id) = std::str::from_utf8(&query.payload).ok().and_then(stars_tx_id) {
        let tx = stars_transactions::get(&ctx.app.db, tx_id).await?;
        ok = stars_precheckout_ok(tx.as_ref(), now_secs());
    }
    ctx.tg
        .invoke(tl::functions::messages::SetBotPrecheckoutResults {
            success: ok,
            query_id: query.query_id,
            error: (!ok).then(|| tr("stars_payment.expired", &[])),
        })
        .await?;
    stop_propagation()
}

async fn payment_received(event: RawEvent) -> HandlerResult {
    let tl::enums::Update::NewMessage(update) = event.update() else {
        return Ok(());
    };
    let tl::enums::Message::Service(service) = &update.message else {
        return Ok(());
    };
    let tl::enums::MessageAction::PaymentSentMe(payment) = &service.action else {
        return Ok(());
    };
    let ctx = event.ctx().clone();

    let Ok(payload) = std::str::from_utf8(&payment.payload) else {
        tracing::error!("Paid Stars invoice with an unreadable payload");
        return Ok(());
    };
    if !payload.starts_with("stars:") {
        return Ok(());
    }
    let Some(tx_id) = stars_tx_id(payload) else {
        tracing::error!("Paid Stars invoice with a malformed payload: payload={payload}");
        return Ok(());
    };

    let Some(tx) = stars_transactions::get(&ctx.app.db, tx_id).await? else {
        tracing::warn!("Stars payment transaction not found: tx_id={tx_id}, payload={payload}");
        return stop_propagation();
    };

    if let Err(err) = credit_stars_payment(&ctx, tx_id, &tx, payment.total_amount).await {
        tracing::error!("Payment handling error for tx_id={tx_id}: {err}");
        let text = format!("Payment handling error: {err}");
        ctx.enqueue_log_markdown(log_type::OTHER, LogText::new(text.clone(), text))
            .await;
    }
    stop_propagation()
}

async fn credit_stars_payment(
    ctx: &Ctx,
    tx_id: i64,
    tx: &StarsTransaction,
    stars: i64,
) -> anyhow::Result<()> {
    let user_id = tx.user_id;
    let toman = tx.amount;
    let setting = settings::get_settings(&ctx.app.db).await;
    let bonus_enabled = setting.as_deref().is_some_and(|s| s.flag("stars_bonus_enabled"));
    let bonus_percent = setting
        .as_deref()
        .and_then(|s| s.get_f64("stars_bonus_percent"))
        .unwrap_or(0.0);
    let bonus = calculate_payment_bonus(toman, bonus_enabled, bonus_percent);
    let total_amount = toman + bonus;

    let Some((_, new_amount)) =
        stars_transactions::approve_and_credit(&ctx.app.db, tx_id, total_amount, now_secs()).await?
    else {
        tracing::warn!("Stars payment already processed or invalid: tx_id={tx_id}");
        return Ok(());
    };

    let mut message_text = tr("stars_payment.paid", &[("amount", &fmt_int_commas(toman))]);
    if bonus > 0 {
        message_text += &tr(
            "stars_payment.bonus",
            &[("amount", &fmt_int_commas(bonus)), ("percent", &bonus_percent)],
        );
        message_text += &tr(
            "stars_payment.total",
            &[("amount", &fmt_int_commas(total_amount))],
        );
    }
    message_text += &tr("stars_payment.invoice_no", &[("number", &tx.invoice_no)]);

    let balance_button = InlineButton::inline(
        tr(
            "stars_payment.balance_button",
            &[("balance", &fmt_int_commas(new_amount))],
        ),
        "no_action",
    );
    SendBuilder::new(ctx.tg.clone(), user_id, message_text)
        .buttons(vec![vec![balance_button]])
        .send()
        .await?;

    ctx.enqueue_log_markdown(
        log_type::STARS,
        LogText::t(
            "admin_logs.stars_paid",
            &[
                ("user_id", &user_id),
                ("amount", &fmt_int_commas(toman)),
                ("stars", &stars),
                ("number", &tx.invoice_no),
            ],
        ),
    )
    .await;
    Ok(())
}
