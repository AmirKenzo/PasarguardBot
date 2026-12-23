use std::sync::Arc;

use grammers_tl_types as tl;

use super::service;
use crate::framework::{EventCommon, HandlerResult, RawEvent, RawFilter};
use crate::plugins::PluginContext;
use crate::plugins::business::bot::BusinessMessage;
use crate::shared::business::access::{ensure_connection_allowed, get_sender_id, is_admin_business_sender};

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_raw(
        RawFilter::new().types(|u| matches!(u, tl::enums::Update::BotNewBusinessMessage(_))),
        handle_business_message,
    );
    Ok(())
}

async fn handle_business_message(event: RawEvent) -> HandlerResult {
    let tl::enums::Update::BotNewBusinessMessage(update) = event.update() else {
        return Ok(());
    };
    let ctx = event.ctx().clone();
    if let Err(err) = handle_inner(ctx, Arc::new(update.clone())).await {
        tracing::error!("Business message handler failed: {err:#}");
    }
    Ok(())
}

async fn handle_inner(
    ctx: pgb_services::Ctx,
    update: Arc<tl::types::UpdateBotNewBusinessMessage>,
) -> anyhow::Result<()> {
    let tl::enums::Message::Message(message) = &update.message else {
        return Ok(());
    };
    let msg = message.message.clone();
    if msg.is_empty() {
        return Ok(());
    }
    let connection_id = update.connection_id.as_str();
    // Messages the bot itself sent through the connection come back without a connection id.
    if connection_id.is_empty() {
        return Ok(());
    }
    let sender_id = get_sender_id(message);
    if !ensure_connection_allowed(&ctx, connection_id, sender_id).await {
        tracing::info!("Access denied for business message: connection_id={connection_id}");
        return Ok(());
    }
    let bm = BusinessMessage::new(ctx.clone(), update.clone())?;
    if is_admin_business_sender(&ctx, &update, sender_id) {
        service::handle_admin_commands(&bm, &update, msg.trim()).await?;
    }
    Ok(())
}
