use crate::keyboards::registry::static_text;
use pgb_domain::repo::{keyboards as keyboards_repo, settings as settings_repo, user as user_repo};
use pgb_services::Ctx;
use pgb_services::billing::direct_pay_flow::{self, TopupStart};
use pgb_services::billing::user_state::{get_data, set_data, set_step};

use super::states::{BALANCE_FLOW_MSG_STEP, DIRECT_PAY_ACTIVE_KEY, STEP_CART_B_CART};
use crate::framework::{CallbackEvent, EventCommon, MessageEvent};
use crate::keyboards::balance::create_inline_cartbcard;
use crate::keyboards::{InlineButton, InlineRows};

pub const CALLBACK_DIRECT_PAY_TOPUP: &str = "direct_pay_topup";

pub async fn direct_pay_balance_rows(ctx: &Ctx) -> InlineRows {
    let label = keyboards_repo::get_button_text(
        &ctx.app.db,
        "bt.menu_add_balance",
        Some(static_text("buttons.bt.menu_add_balance")),
    )
    .await;
    vec![vec![InlineButton::inline(&label, CALLBACK_DIRECT_PAY_TOPUP)]]
}

async fn payment_menu_buttons(ctx: &Ctx, user_id: i64) -> anyhow::Result<Option<InlineRows>> {
    let Some(settings) = settings_repo::get_settings(&ctx.app.db).await else {
        return Ok(None);
    };
    let safe = user_repo::read_user(&ctx.app.db, user_id)
        .await?
        .and_then(|user| user.safe_mode)
        .unwrap_or(false);
    Ok(Some(
        create_inline_cartbcard(ctx, safe, &settings, Some(user_id)).await,
    ))
}

async fn remember_flow_message(ctx: &Ctx, user_id: i64, message_id: i64) {
    set_data(ctx, user_id, BALANCE_FLOW_MSG_STEP, message_id).await;
    set_step(ctx, user_id, STEP_CART_B_CART).await;
}

pub async fn start_direct_pay_topup(event: &CallbackEvent) -> anyhow::Result<bool> {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let TopupStart::Ready { intro } = direct_pay_flow::prepare_direct_pay_topup(&ctx, user_id).await? else {
        return Ok(false);
    };
    let Some(buttons) = payment_menu_buttons(&ctx, user_id).await? else {
        return Ok(false);
    };
    let message_id = match event.edit(intro.clone()).buttons(buttons.clone()).send().await {
        Ok(()) => i64::from(event.message_id()),
        Err(_) => {
            let sent = event.respond(intro).buttons(buttons).send().await?;
            sent.id.map_or(0, i64::from)
        }
    };
    remember_flow_message(&ctx, user_id, message_id).await;
    Ok(true)
}

pub async fn resume_direct_pay_callback(event: &CallbackEvent) -> anyhow::Result<bool> {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let Some(intro) = resume_intro(&ctx, user_id).await else {
        return Ok(false);
    };
    let Some(buttons) = payment_menu_buttons(&ctx, user_id).await? else {
        return Ok(false);
    };
    let message_id = match event.edit(intro.clone()).buttons(buttons.clone()).send().await {
        Ok(()) => i64::from(event.message_id()),
        Err(_) => {
            let sent = event.respond(intro).buttons(buttons).send().await?;
            sent.id.map_or(0, i64::from)
        }
    };
    remember_flow_message(&ctx, user_id, message_id).await;
    Ok(true)
}

pub async fn resume_direct_pay_message(event: &MessageEvent) -> anyhow::Result<bool> {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let Some(intro) = resume_intro(&ctx, user_id).await else {
        return Ok(false);
    };
    let Some(buttons) = payment_menu_buttons(&ctx, user_id).await? else {
        return Ok(false);
    };
    let sent = event.respond(intro).buttons(buttons).send().await?;
    remember_flow_message(&ctx, user_id, sent.id.map_or(0, i64::from)).await;
    Ok(true)
}

async fn resume_intro(ctx: &Ctx, user_id: i64) -> Option<String> {
    if !is_active(ctx, user_id).await {
        return None;
    }
    direct_pay_flow::resume_direct_pay_intro(ctx, user_id).await
}

pub async fn is_active(ctx: &Ctx, user_id: i64) -> bool {
    super::messages::is_truthy(&get_data(ctx, user_id, DIRECT_PAY_ACTIVE_KEY).await)
}
