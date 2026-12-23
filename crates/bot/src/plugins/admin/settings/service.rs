use std::sync::Arc;

use pgb_domain::models::Settings;
use pgb_services::Ctx;
use pgb_services::theme::catalog::catalog_entry;

use crate::framework::{CallbackEvent, EventCommon};
use crate::keyboards::settings::{
    SettingsView, create_buttons_settings, get_settings_menu_text, settings_menu_rich_blocks,
};
use crate::plugins::admin::info_bot::rich::send_rich_blocks;
use crate::plugins::user::services::rich::edit_rich_message;
use crate::plugins::user::start::helpers::is_start_reaction_enabled;

pub async fn send_settings_menu(ctx: &Ctx, chat_id: i64, settings: Option<Arc<Settings>>) {
    let view = SettingsView {
        settings: settings.as_deref(),
        start_reaction: is_start_reaction_enabled(ctx).await,
    };
    let blocks = settings_menu_rich_blocks(view, None);
    if let Err(rich_exc) = send_rich_blocks(ctx, chat_id, blocks).await {
        tracing::warn!("settings menu rich send failed, falling back: {rich_exc}");
        let buttons = create_buttons_settings(view, None);
        let _ = crate::plugins::admin::plans::service::send_to(ctx, chat_id, get_settings_menu_text(None))
            .buttons(buttons)
            .await;
    }
}

pub async fn edit_settings_menu(
    event: &CallbackEvent,
    settings: Option<Arc<Settings>>,
    section_key: Option<&str>,
) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let view = SettingsView {
        settings: settings.as_deref(),
        start_reaction: is_start_reaction_enabled(ctx).await,
    };
    let blocks = settings_menu_rich_blocks(view, section_key);
    if let Err(rich_exc) = edit_rich_message(ctx, event, blocks, None).await {
        tracing::warn!("settings menu rich edit failed, falling back: {rich_exc}");
        let buttons = create_buttons_settings(view, section_key);
        event
            .edit(get_settings_menu_text(section_key))
            .buttons(buttons)
            .await?;
    }
    Ok(())
}

pub fn key_title_and_section(key: &str) -> (Option<String>, Option<String>) {
    match catalog_entry(key) {
        Some(entry) => (Some(entry.title.clone()), Some(entry.section.clone())),
        None => (None, None),
    }
}

pub fn placeholder_desc(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}
