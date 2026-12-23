use crate::keyboards::registry::is_menu_button;
use crate::keyboards::registry::static_text;
use pgb_domain::repo::reseller_accounts;
use pgb_services::Ctx;

use crate::framework::{AnyEvent, EventCommon, HandlerResult, MessageEvent, MessageFilter};
use crate::keyboards::reseller as rs;
use crate::plugins::PluginContext;
use crate::plugins::user::reseller::bot_reseller::my_rows;
use crate::plugins::user::reseller::helpers::{
    Rows, buy_reseller_open, reseller_text, send_text, show_reseller_panel_picker, to_button,
};
use crate::plugins::user::reseller::keyboards::build_my_resellers_list_buttons;
use crate::plugins::user::reseller::states::RESELLER_FLOW_MSG_KEY;
use crate::state;

async fn is_buy_button(ctx: &Ctx, text: &str) -> bool {
    is_menu_button(&ctx.app.db, "bt.menu_buy_reseller", text).await
}

async fn is_list_button(ctx: &Ctx, text: &str) -> bool {
    is_menu_button(&ctx.app.db, "bt.menu_my_resellers", text).await
}

pub async fn send_my_resellers_list(event: &AnyEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let accounts = reseller_accounts::get_accounts_by_user(&ctx.app.db, user_id).await;
    let bot_rows = my_rows(ctx, user_id).await;
    if accounts.is_empty() && bot_rows.is_empty() {
        let mut buttons: Rows = Vec::new();
        if buy_reseller_open(ctx).await {
            buttons.push(vec![to_button(rs::rs_buy_start_button(ctx).await)]);
        }
        let text = reseller_text(ctx, "reseller_my_list_empty", Some(user_id), &[]).await;
        let rows = (!buttons.is_empty()).then_some(buttons);
        send_text(event, &text, rows).await?;
        return Ok(());
    }

    let text = reseller_text(
        ctx,
        "reseller_my_list_intro",
        Some(user_id),
        &[("count", (accounts.len() + bot_rows.len()).to_string())],
    )
    .await;
    let mut buttons = bot_rows;
    buttons.extend(build_my_resellers_list_buttons(&accounts).await);
    send_text(event, &text, Some(buttons)).await
}

async fn reseller_menu_message(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let msg = event.raw_text().trim().to_string();

    if is_buy_button(ctx, &msg).await {
        if !buy_reseller_open(ctx).await {
            send_text(
                &AnyEvent::Message(event.clone()),
                static_text("shop.sale_closed"),
                None,
            )
            .await?;
            return Ok(());
        }
        let step = state::get_step(ctx, user_id).await.unwrap_or_default();
        if step == "panel" || step.starts_with("reseller_plan_") {
            state::set_step(ctx, user_id, "home").await;
        }
        state::delete_data(ctx, user_id, RESELLER_FLOW_MSG_KEY).await;
        show_reseller_panel_picker(&AnyEvent::Message(event.clone())).await?;
        return Ok(());
    }

    if is_list_button(ctx, &msg).await {
        send_my_resellers_list(&AnyEvent::Message(event.clone())).await?;
    }
    Ok(())
}

async fn reseller_menu_filter(event: MessageEvent) -> bool {
    if !event.is_private() {
        return false;
    }
    let text = event.raw_text().trim().to_string();
    if text.is_empty() {
        return false;
    }
    is_buy_button(event.ctx(), &text).await || is_list_button(event.ctx(), &text).await
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_message(
        MessageFilter::new().incoming().func(reseller_menu_filter),
        reseller_menu_message,
    )?;
    Ok(())
}
