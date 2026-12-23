use pgb_core::i18n::tr;
use pgb_services::backups::{channel_configured, channel_not_set, interval_hours, run_backup_and_send};

use super::service::{back_to_menu, backup_menu};
use super::states::{BACKUP_MENU, BACKUP_RUN_NOW, BACKUP_SET_INTERVAL, CALLBACKS, INTERVAL_STEP, MENU_STEP};
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult};
use crate::plugins::PluginContext;
use crate::state;

async fn backup_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let (text, buttons) = match event.data_str().as_str() {
        BACKUP_MENU => {
            state::set_step(ctx, user_id, MENU_STEP).await;
            backup_menu(ctx, "").await?
        }
        BACKUP_SET_INTERVAL => {
            state::set_step(ctx, user_id, INTERVAL_STEP).await;
            let text = tr(
                "admin_backup.interval_prompt",
                &[("hours", &(interval_hours(ctx).await))],
            );
            (text, back_to_menu())
        }
        BACKUP_RUN_NOW if !channel_configured(ctx).await? => {
            event
                .answer_alert(tr("admin_backup.channel_missing_alert", &[]))
                .await?;
            backup_menu(ctx, channel_not_set()).await?
        }
        _ => {
            event.answer().await?;
            event.edit(tr("admin_backup.running", &[])).await?;
            let result = run_backup_and_send(ctx, "manual").await?;
            backup_menu(ctx, &result.message).await?
        }
    };
    event.edit(text).buttons(buttons).await?;
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(
        CallbackFilter::new().func_sync(|event| {
            event.bot().is_admin(event.sender_id()) && CALLBACKS.contains(&event.data_str().as_str())
        }),
        backup_callback,
    )?;
    Ok(())
}
