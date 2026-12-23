use std::time::Instant;

use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter};
use crate::plugins::PluginContext;

async fn ping_pong(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let started = Instant::now();
    let message = event.reply("**Pong!**").await?;
    message
        .edit(format!(
            "**Pong!**\nTook `{:.3}` seconds",
            started.elapsed().as_secs_f64()
        ))
        .await?;
    Ok(())
}

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .pattern(r"/ping$")
            .incoming()
            .from_users(admins),
        ping_pong,
    )?;
    Ok(())
}
