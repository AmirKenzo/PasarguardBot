use pgb_core::i18n::{DEFAULT_LANGUAGE, is_text, language_code, tr};
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::keyboards::{self as keyboard_repo, ButtonUpdate};
use pgb_domain::repo::{bot_texts, settings as settings_repo};
use pgb_domain::texts::default_bot_text;

use super::service::{key_title_and_section, send_settings_menu};
use super::states::{PANEL_STEP, SETTINGS_ADMIN_STEPS, parse_stored_page};

use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation};
use crate::keyboards::common::extract_custom_emoji_document_id;
use crate::keyboards::customization::{
    create_keyboard_button_config_view, create_keyboard_buttons_admin_buttons,
};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::keyboards::registry::button_title;
use crate::keyboards::texts::{create_text_sections_buttons, render_stored_text_html};
use crate::plugins::PluginContext;
use crate::plugins::admin::plans::service::{edit_message, send_to};
use crate::shared::utils::pytext::{py_int_text, py_isdigit};
use crate::state;

fn back_row(data: String) -> InlineRows {
    vec![vec![InlineButton::inline(tr("common.back", &[]), data)]]
}

async fn message_handler_settings(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx();
    if state::get_step(ctx, event.sender_id()).await.as_deref() != Some(PANEL_STEP) {
        return Ok(());
    }
    tracing::info!("message_handler_settings");
    let settings = settings_repo::get_settings(&ctx.app.db).await;
    send_settings_menu(ctx, event.chat_id(), settings).await;
    Ok(())
}

fn is_settings_menu_text(text: &str) -> bool {
    is_text("admin_menu.bot_texts", text) || is_text("admin_menu.keyboard_buttons", text)
}

async fn settings_admin_filter(event: MessageEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) {
        return false;
    }
    let msg = py_strip(event.text());
    let step = state::get_step(event.ctx(), event.sender_id()).await;
    let Some(step) = step else {
        return false;
    };
    if step == PANEL_STEP && is_settings_menu_text(msg) {
        return true;
    }
    if SETTINGS_ADMIN_STEPS.contains(&step.as_str()) {
        return true;
    }
    step.starts_with("edit_keyboard:")
        || step.starts_with("edit_text:")
        || step.starts_with("edit_banner_url:")
}

async fn current_step(event: &MessageEvent) -> String {
    state::get_step(event.ctx(), event.sender_id())
        .await
        .unwrap_or_default()
}

fn keyboard_title(key: &str) -> String {
    button_title(key).unwrap_or(key).to_string()
}

async fn save_keyboard_text(event: &MessageEvent, step: &str, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let parts: Vec<&str> = step.split(':').collect();
    let button_key = parts.get(1).copied().filter(|key| !key.is_empty());
    let page = match parts.get(2) {
        Some(raw) => py_int_text(raw)
            .ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: {raw:?}"))?,
        None => 1,
    };

    match button_key {
        None => {
            event
                .respond(tr("admin_settings.button_key_invalid", &[]))
                .await?;
        }
        Some(button_key) => {
            let db = &ctx.app.db;
            let lang = parts
                .get(3)
                .and_then(|raw| language_code(raw))
                .unwrap_or(DEFAULT_LANGUAGE);
            let reset = lang != DEFAULT_LANGUAGE && msg.to_lowercase() == "/skip";
            let msg = if reset { "" } else { msg };
            let saved = if lang == DEFAULT_LANGUAGE {
                keyboard_repo::set_button_text(db, button_key, msg, None).await
            } else {
                keyboard_repo::set_button_label(db, button_key, lang, msg).await
            };
            let prev_msg_id = state::get_data(ctx, user_id, "edit_keyboard_msg_id").await;
            let prev_msg_id = super::states::as_int(&prev_msg_id).filter(|id| *id != 0);
            if saved {
                let pretty = keyboard_title(button_key);
                let (_, config_buttons) = create_keyboard_button_config_view(ctx, button_key, page).await;
                let saved_key = if lang == DEFAULT_LANGUAGE {
                    "admin_settings.button_text_saved"
                } else {
                    "admin_settings.button_text_saved_translation"
                };
                let text = tr(saved_key, &[("pretty", &pretty)]);
                let edited = match prev_msg_id {
                    Some(id) => match edit_message(ctx, user_id, id as i32, text.clone())
                        .buttons(config_buttons.clone())
                        .await
                    {
                        Ok(_) => true,
                        Err(err) => {
                            tracing::error!("Error editing previous message: {err}");
                            false
                        }
                    },
                    None => false,
                };
                if !edited {
                    event.respond(text).buttons(config_buttons).await?;
                }
            } else {
                let error_message = tr("admin_settings.button_text_failed", &[]);
                let buttons = back_row(format!("keyboard_page:{page}"));
                let edited = match prev_msg_id {
                    Some(id) => edit_message(ctx, user_id, id as i32, error_message.clone())
                        .buttons(buttons.clone())
                        .await
                        .is_ok(),
                    None => false,
                };
                if !edited {
                    event.respond(error_message).buttons(buttons).await?;
                }
            }
        }
    }
    state::set_data(ctx, user_id, "edit_keyboard_msg_id", "").await;
    state::set_step(ctx, user_id, PANEL_STEP).await;
    stop_propagation()
}

async fn set_keyboard_icon(event: &MessageEvent, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_id = event.sender_id();
    let button_key = state::get_data(ctx, user_id, "keyboard_btn_key").await;
    let button_key = match button_key {
        serde_json::Value::String(text) if !text.is_empty() => Some(text),
        serde_json::Value::Null | serde_json::Value::String(_) => None,
        other => Some(other.to_string()),
    };
    let page = parse_stored_page(&state::get_data(ctx, user_id, "keyboard_btn_page").await);
    let Some(button_key) = button_key else {
        event
            .respond(tr("admin_settings.button_key_missing", &[]))
            .await?;
        state::set_step(ctx, user_id, PANEL_STEP).await;
        return Ok(());
    };

    let saved = if py_strip(msg).to_lowercase() == "/skip" {
        keyboard_repo::set_button(
            db,
            &button_key,
            ButtonUpdate {
                clear_icon: true,
                ..ButtonUpdate::default()
            },
        )
        .await
    } else {
        let Some(icon_id) = extract_custom_emoji_document_id(event.text(), event.entities(), event.media())
        else {
            event
                .respond(tr("admin_settings.emoji_invalid", &[]))
                .buttons(back_row(format!("edit_keyboard:{button_key}:{page}")))
                .await?;
            return stop_propagation();
        };
        keyboard_repo::set_button(
            db,
            &button_key,
            ButtonUpdate {
                button_icon: Some(icon_id),
                ..ButtonUpdate::default()
            },
        )
        .await
    };

    state::delete_data(ctx, user_id, "keyboard_btn_key").await;
    state::delete_data(ctx, user_id, "keyboard_btn_page").await;
    state::set_step(ctx, user_id, PANEL_STEP).await;
    let pretty = keyboard_title(&button_key);
    let (_, config_buttons) = create_keyboard_button_config_view(ctx, &button_key, page).await;
    let head = if saved {
        tr("admin_settings.icon_saved", &[])
    } else {
        tr("admin_settings.icon_failed", &[])
    };
    event
        .respond(tr(
            "admin_settings.icon_result",
            &[("head", &head), ("pretty", &pretty)],
        ))
        .buttons(config_buttons)
        .await?;
    stop_propagation()
}

async fn preview_text(event: &MessageEvent, step: &str, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let parts: Vec<&str> = step.split(':').collect();
    if parts.len() < 3 {
        return Ok(());
    }
    let key = parts[1];
    let lang_code = parts[2];
    let sections_page = match parts.get(3).filter(|raw| py_isdigit(raw)) {
        Some(raw) => py_int_text(raw).unwrap_or(1),
        None => parse_stored_page(&state::get_data(ctx, user_id, "text_sections_page").await),
    };
    if key.is_empty() || lang_code.is_empty() {
        event
            .respond(tr("admin_settings.text_key_or_language_invalid", &[]))
            .await?;
        return Ok(());
    }
    let (title, _) = key_title_and_section(key);
    let pretty = title.unwrap_or_else(|| key.to_string());
    let preview = tr(
        "admin_settings.text_preview",
        &[("pretty", &pretty), ("text", &render_stored_text_html(Some(msg)))],
    );
    let buttons = vec![
        vec![InlineButton::inline(
            tr("admin_settings.confirm_save_button", &[]),
            format!("confirm_save_text:{key}:{lang_code}:{sections_page}"),
        )],
        vec![InlineButton::inline(
            tr("admin_settings.cancel_save_button", &[]),
            format!("cancel_save_text:{key}:{lang_code}:{sections_page}"),
        )],
    ];
    state::set_data(ctx, user_id, "pending_text_value", msg).await;
    let prev_msg_id = state::get_data(ctx, user_id, "edit_text_msg_id").await;
    if let Some(prev) = super::states::as_int(&prev_msg_id).filter(|id| *id != 0)
        && let Err(err) = ctx.tg.delete_messages(user_id, &[prev as i32], true).await
    {
        tracing::error!("Error deleting previous message: {err}");
    }
    let sent = event.respond(preview).buttons(buttons).html().await?;
    let sent_id = sent.id.map_or_else(|| "None".to_string(), |id| id.to_string());
    state::set_data(ctx, user_id, "edit_text_msg_id", sent_id).await;
    Ok(())
}

async fn save_banner_url(event: &MessageEvent, step: &str, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_id = event.sender_id();
    let parts: Vec<&str> = step.split(':').collect();
    let key = parts.get(1).copied().filter(|key| !key.is_empty());
    let lang_code = parts.get(2).copied();
    let Some(key) = key else {
        event.respond(tr("admin_settings.text_key_invalid", &[])).await?;
        return Ok(());
    };
    let existing = bot_texts::get_bot_text(db, key, lang_code).await;
    let current_value = match &existing {
        Some(row) => row.value.clone(),
        None => default_bot_text(&ctx.app.i18n, key, lang_code).unwrap_or_default(),
    };
    let current_position = existing.as_ref().and_then(|row| row.banner_position.clone());
    let banner_url = Some(py_strip(msg)).filter(|url| !url.is_empty());
    let saved = bot_texts::set_text(
        db,
        key,
        &current_value,
        lang_code,
        banner_url,
        current_position.as_deref(),
    )
    .await;
    let sections_page = parse_stored_page(&state::get_data(ctx, user_id, "text_sections_page").await);
    let lang = lang_code.unwrap_or("None");
    if saved {
        let text = if banner_url.is_some() {
            tr("admin_settings.banner_saved", &[])
        } else {
            tr("admin_settings.banner_deleted", &[])
        };
        event
            .respond(text)
            .buttons(back_row(format!("edit_text:{key}:{lang}:{sections_page}")))
            .await?;
        state::set_step(ctx, user_id, &format!("edit_text:{key}:{lang}:{sections_page}")).await;
    } else {
        event.respond(tr("admin_settings.banner_failed", &[])).await?;
    }
    Ok(())
}

async fn message_handler_settings_admin(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let msg = py_strip(event.text()).to_string();

    let step = current_step(&event).await;
    if step == PANEL_STEP && is_text("admin_menu.bot_texts", &msg) {
        state::set_data(ctx, user_id, "text_sections_page", "1").await;
        send_to(ctx, user_id, tr("admin_settings.texts_intro", &[]))
            .buttons(create_text_sections_buttons(1, 8))
            .await?;
        return Ok(());
    }
    if step == PANEL_STEP && is_text("admin_menu.keyboard_buttons", &msg) {
        let sent = send_to(ctx, user_id, tr("admin_settings.keyboard_intro", &[]))
            .buttons(create_keyboard_buttons_admin_buttons(ctx, 1).await)
            .await?;
        let sent_id = sent.id.map_or_else(|| "None".to_string(), |id| id.to_string());
        state::set_data(ctx, user_id, "edit_keyboard_msg_id", sent_id).await;
        return Ok(());
    }

    let step = current_step(&event).await;
    if step.starts_with("edit_keyboard:") && !msg.is_empty() {
        return save_keyboard_text(&event, &step, &msg).await;
    }
    if step == "keyboard_btn_set_icon" && !msg.is_empty() {
        return set_keyboard_icon(&event, &msg).await;
    }
    if step.starts_with("edit_text:") && !msg.is_empty() {
        return preview_text(&event, &step, &msg).await;
    }
    if step.starts_with("edit_banner_url:") {
        return save_banner_url(&event, &step, &msg).await;
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .func_sync(|event: &MessageEvent| is_text("admin_menu.settings", event.text()))
            .incoming()
            .from_users(admins.clone()),
        message_handler_settings,
    )?;
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .func(settings_admin_filter)
            .from_users(admins),
        message_handler_settings_admin,
    )?;
    Ok(())
}
