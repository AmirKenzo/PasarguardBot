use pgb_core::i18n::{is_text, tr};
use pgb_domain::pyfmt::py_strip;

use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation};
use crate::plugins::PluginContext;
use crate::shared::utils::miniapp::send_miniapp_launcher;

async fn open_webapp(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    send_miniapp_launcher(
        &event,
        &tr("admin_home.open_webapp", &[]),
        &tr("admin_home.webapp_test_intro", &[]),
        false,
        None,
    )
    .await?;
    Ok(())
}

fn web_panel_filter(event: &MessageEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) || !event.is_private() {
        return false;
    }
    is_text("admin_menu.web_panel", py_strip(event.text()))
}

async fn open_web_panel(event: MessageEvent) -> HandlerResult {
    send_miniapp_launcher(
        &event,
        &tr("admin_menu.web_panel", &[]),
        &tr("admin_home.web_panel_intro", &[]),
        true,
        None,
    )
    .await?;
    stop_propagation()
}

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .pattern("/webapp$")
            .from_users(admins),
        open_webapp,
    )?;
    kenzo.on_message(
        MessageFilter::new().incoming().func_sync(web_panel_filter),
        open_web_panel,
    )?;
    Ok(())
}
