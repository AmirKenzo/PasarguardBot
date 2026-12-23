use pgb_core::i18n::tr;
use pgb_domain::repo::log_channels;
use pgb_domain::repo::settings as settings_repo;
use serde_json::Value;

use super::keyboards::{back_rows, destination_type_rows, main_menu_buttons, set_all_destination_rows};
use super::service::{LOG_LANGUAGE_SETTING, get_log_language, next_log_language};
use super::states::{
    BACK_TO_ADMIN_PANEL, BACK_TO_LOG_MANAGEMENT, LOG_DEST_CHANNEL_PREFIX, LOG_DEST_SUPERGROUP_PREFIX,
    LOG_LANGUAGE_TOGGLE, LOG_MANAGEMENT_STEP, LOG_SET_ALL, LOG_SHOW_STATUS, LOG_TYPE_PREFIX,
    SET_LOG_CHANNEL_PREFIX, SET_LOG_SUPERGROUP_PREFIX, SHOW_LOG_STATUS_STEP,
};
use super::texts;
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult, stop_propagation};
use crate::plugins::PluginContext;
use crate::plugins::admin::admin_home::edit_to_admin_home;
use crate::state;

fn is_log_callback(data: &str) -> bool {
    [
        BACK_TO_LOG_MANAGEMENT,
        BACK_TO_ADMIN_PANEL,
        LOG_SHOW_STATUS,
        LOG_SET_ALL,
        LOG_LANGUAGE_TOGGLE,
    ]
    .contains(&data)
        || data.starts_with(LOG_TYPE_PREFIX)
        || data.starts_with(LOG_DEST_CHANNEL_PREFIX)
        || data.starts_with(LOG_DEST_SUPERGROUP_PREFIX)
}

async fn show_log_management_menu(event: &CallbackEvent) -> HandlerResult {
    state::set_step(event.ctx(), event.sender_id(), LOG_MANAGEMENT_STEP).await;
    event
        .edit(tr("admin_log_channels.menu", &[]))
        .buttons(main_menu_buttons(get_log_language(event.ctx()).await))
        .await?;
    Ok(())
}

async fn toggle_log_language(event: &CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let Some(settings) = settings_repo::get_settings(&ctx.app.db).await else {
        event
            .answer_alert(tr("admin_log_channels.settings_missing", &[]))
            .await?;
        return Ok(());
    };
    let language = next_log_language(get_log_language(ctx).await);
    settings_repo::update_setting(
        &ctx.app.db,
        settings.id,
        &[(LOG_LANGUAGE_SETTING, Value::from(language))],
    )
    .await;
    event.answer_text(texts::log_language_text(language)).await?;
    show_log_management_menu(event).await
}

fn second_part(data: &str) -> anyhow::Result<&str> {
    data.split(':')
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("list index out of range"))
}

async fn callback_log_admin(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let data = event.data_str();

    if data == BACK_TO_LOG_MANAGEMENT {
        show_log_management_menu(&event).await?;
    } else if data == BACK_TO_ADMIN_PANEL {
        edit_to_admin_home(&event).await?;
    } else if data == LOG_SHOW_STATUS {
        state::set_step(&ctx, user_id, SHOW_LOG_STATUS_STEP).await;
        let all_logs = log_channels::get_all_log_channels(&ctx.app.db).await?;
        if all_logs.is_empty() {
            event
                .edit(tr("admin_log_channels.status_empty", &[]))
                .buttons(back_rows())
                .await?;
        } else {
            let mut status_text = tr("admin_log_channels.status_header", &[]);
            for log in &all_logs {
                status_text.push_str(&texts::status_line(log));
            }
            event.edit(status_text).buttons(back_rows()).await?;
        }
    } else if data == LOG_SET_ALL {
        state::set_step(&ctx, user_id, LOG_MANAGEMENT_STEP).await;
        event
            .edit(tr("admin_log_channels.set_all_destination", &[]))
            .buttons(set_all_destination_rows())
            .await?;
    } else if data == LOG_LANGUAGE_TOGGLE {
        toggle_log_language(&event).await?;
    } else if let Some(log_type) = data.strip_prefix(LOG_TYPE_PREFIX) {
        state::set_step(&ctx, user_id, LOG_MANAGEMENT_STEP).await;
        event
            .edit(texts::destination_menu_text(log_type))
            .buttons(destination_type_rows(log_type))
            .await?;
    } else if data.starts_with(LOG_DEST_CHANNEL_PREFIX) {
        let log_type = second_part(&data)?;
        state::set_step(&ctx, user_id, &format!("{SET_LOG_CHANNEL_PREFIX}{log_type}")).await;
        event
            .edit(texts::channel_setup_text(log_type))
            .buttons(back_rows())
            .await?;
    } else if data.starts_with(LOG_DEST_SUPERGROUP_PREFIX) {
        let log_type = second_part(&data)?;
        state::set_step(&ctx, user_id, &format!("{SET_LOG_SUPERGROUP_PREFIX}{log_type}")).await;
        event
            .edit(texts::supergroup_setup_text(log_type))
            .buttons(back_rows())
            .await?;
    }

    stop_propagation()
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_callback(
        CallbackFilter::new().func_sync(move |event: &CallbackEvent| {
            admins.contains(&event.sender_id()) && is_log_callback(&event.data_str())
        }),
        callback_log_admin,
    )?;
    Ok(())
}
