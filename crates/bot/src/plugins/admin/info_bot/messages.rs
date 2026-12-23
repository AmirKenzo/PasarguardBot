use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter};
use crate::plugins::PluginContext;
use pgb_core::i18n::is_text;

use super::{keyboards, rich, service};

async fn message_handler_infobot(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let payload = service::main_payload(&ctx, false).await?;
    let blocks = service::main_rich_blocks(&payload);
    if let Err(rich_exc) = rich::send_rich_blocks(&ctx, event.chat_id(), blocks).await {
        tracing::warn!("stats:main rich send failed, falling back: {rich_exc}");
        event
            .reply(service::main_text(&payload))
            .buttons(keyboards::main_menu_buttons())
            .await?;
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .func_sync(|event: &MessageEvent| is_text("admin_menu.stats", event.text()))
            .incoming()
            .from_users(admins),
        message_handler_infobot,
    )?;
    Ok(())
}
