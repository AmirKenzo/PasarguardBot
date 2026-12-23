use crate::keyboards::registry::is_menu_button;
use crate::keyboards::registry::static_text;
use pgb_core::send_queue::ButtonStyle;
use pgb_domain::repo::settings;
use pgb_domain::texts::{default_bot_text, get_bot_text};

use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation};
use crate::keyboards::common::keyboard_button_config;
use crate::keyboards::home::{MINIAPP_MODE_OFF, miniapp_mode};
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::PluginContext;
use crate::shared::utils::miniapp::send_miniapp_launcher;

pub const MODULE_NAME: &str = "user.miniapp";
pub const MODULE_DESCRIPTION: &str = "Mini app entry button";

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_message(
        MessageFilter::new().incoming().func(miniapp_button_filter),
        bot_is_offline(miniapp_button_handler),
    )?;
    Ok(())
}

async fn miniapp_button_filter(event: MessageEvent) -> bool {
    if !event.is_private() || event.is_channel() {
        return false;
    }
    let ctx = event.ctx();
    let setting = settings::get_settings(&ctx.app.db).await;
    if miniapp_mode(ctx, setting.as_deref()) == MINIAPP_MODE_OFF {
        return false;
    }
    let msg = event.text().trim();
    is_menu_button(&ctx.app.db, "bt.menu_miniapp", msg).await
}

async fn miniapp_button_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let (label, style): (String, Option<ButtonStyle>) = keyboard_button_config(
        db,
        "bt.menu_miniapp_open",
        static_text("buttons.bt.menu_miniapp_open"),
        Some("primary"),
        None,
    )
    .await;
    let default_intro = default_bot_text(&ctx.app.i18n, "miniapp_launcher_message", None).unwrap_or_default();
    let intro = get_bot_text(db, "miniapp_launcher_message", &default_intro, None).await;
    send_miniapp_launcher(&event, &label, &intro, false, style).await?;
    stop_propagation()
}
