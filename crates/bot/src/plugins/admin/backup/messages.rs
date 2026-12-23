use pgb_core::i18n::{is_text, tr};
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::settings as settings_repo;
use serde_json::Value;

use super::service::{back_to_menu, backup_menu};
use super::states::{INTERVAL_STEP, MENU_STEP};
use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation};
use crate::plugins::PluginContext;
use crate::shared::utils::pytext::{digits_to_i64, py_isdigit};
use crate::state;

async fn message_filter(event: MessageEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) || !event.is_private() {
        return false;
    }
    let msg = py_strip(event.text());
    is_text("admin_menu.backup", msg)
        || (!msg.is_empty()
            && state::get_step(event.ctx(), event.sender_id()).await.as_deref() == Some(INTERVAL_STEP))
}

async fn backup_message(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let msg = py_strip(event.text());
    if !is_text("admin_menu.backup", msg) {
        let Some(hours) = Some(msg).filter(|msg| py_isdigit(msg)).and_then(digits_to_i64) else {
            event
                .respond(tr("admin_backup.interval_not_a_number", &[]))
                .buttons(back_to_menu())
                .await?;
            return stop_propagation();
        };
        let Some(settings) = settings_repo::get_settings(&ctx.app.db).await else {
            event.respond(tr("admin_backup.settings_missing", &[])).await?;
            return stop_propagation();
        };
        settings_repo::update_setting(
            &ctx.app.db,
            settings.id,
            &[("backup_interval_hours", Value::from(hours))],
        )
        .await;
        let notice = if hours == 0 {
            tr("admin_backup.auto_disabled", &[])
        } else {
            tr("admin_backup.interval_saved", &[("hours", &hours)])
        };
        event.respond(notice).await?;
    }
    state::set_step(ctx, event.sender_id(), MENU_STEP).await;
    let (text, buttons) = backup_menu(ctx, "").await?;
    event.respond(text).buttons(buttons).await?;
    stop_propagation()
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_message(
        MessageFilter::new().incoming().func(message_filter),
        backup_message,
    )?;
    Ok(())
}
