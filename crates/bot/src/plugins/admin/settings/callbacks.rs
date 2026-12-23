use pgb_core::i18n::{DEFAULT_LANGUAGE, language_code, tr};
use pgb_domain::db::json_truthy;
use pgb_domain::repo::keyboards::{self as keyboard_repo, ButtonUpdate};
use pgb_domain::repo::{bot_texts, settings as settings_repo};
use pgb_domain::texts::keyboard_button_default;
use pgb_services::theme::catalog::{text_keys_config, text_sections};
use pgb_telegram::format::escape_html;
use serde_json::Value;

use super::service::{edit_settings_menu, key_title_and_section, placeholder_desc};
use super::states::{
    PANEL_STEP, SETTINGS_CALLBACK_PREFIXES, SETTINGS_MENU_PATTERN, SETTINGS_TOGGLE_PREFIX, parse_stored_page,
};
use super::texts::{API_KEY_LOGIN_MODE_FLOW, flow_next, keyboard_page_title};
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult, stop_propagation};
use crate::keyboards::customization::{
    create_keyboard_button_config_view, create_keyboard_buttons_admin_buttons,
};
use crate::keyboards::home::stored_miniapp_mode;
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::keyboards::registry::{button_title, style_label};
use crate::keyboards::settings::{
    MINIAPP_MODE_FLOW, START_REACTION, get_api_key_login_mode_text, get_miniapp_mode_text,
    get_settings_menu_item, get_settings_menu_section, get_settings_section_key_for_attr,
};
use crate::keyboards::texts::{
    build_edit_text_view, create_language_select_buttons, create_text_keys_buttons,
    create_text_sections_buttons,
};
use crate::plugins::PluginContext;
use crate::plugins::user::start::helpers::toggle_start_reaction;
use crate::shared::utils::miniapp::miniapp_ready;
use crate::shared::utils::pytext::{py_int_text, py_isdigit};
use crate::state;

fn back_row(data: String) -> InlineRows {
    vec![vec![InlineButton::inline(tr("common.back", &[]), data)]]
}

fn int_part(parts: &[&str], index: usize) -> anyhow::Result<Option<i64>> {
    match parts.get(index) {
        Some(raw) => py_int_text(raw)
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: {raw:?}")),
        None => Ok(None),
    }
}

fn digit_part(parts: &[&str], index: usize) -> Option<i64> {
    parts
        .get(index)
        .filter(|raw| py_isdigit(raw))
        .and_then(|raw| py_int_text(raw))
}

fn section_exists(section: &str) -> bool {
    text_sections().iter().any(|s| s.key == section)
}

async fn clear_edit_text_step(event: &CallbackEvent) {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    if state::get_step(ctx, user_id)
        .await
        .is_some_and(|step| step.starts_with("edit_text:"))
    {
        state::set_step(ctx, user_id, PANEL_STEP).await;
        state::set_data(ctx, user_id, "pending_text_value", "").await;
        state::set_data(ctx, user_id, "edit_text_msg_id", "").await;
    }
}

async fn callback_settings_menu_page(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    if state::get_step(ctx, event.sender_id()).await.as_deref() != Some(PANEL_STEP) {
        return Ok(());
    }
    let data = event.data_str();
    let section_key = if data == "settings_menu" || data == "settings_menu:home" {
        None
    } else {
        Some(data.strip_prefix("settings_menu:").unwrap_or(&data).to_string())
    };
    if let Some(key) = section_key.as_deref().filter(|key| !key.is_empty())
        && get_settings_menu_section(Some(key)).is_none()
    {
        event
            .answer_alert(tr("admin_settings.section_not_found", &[]))
            .await?;
        return Ok(());
    }
    event.answer().await?;
    let settings = settings_repo::get_settings(&ctx.app.db).await;
    edit_settings_menu(&event, settings, section_key.as_deref()).await?;
    Ok(())
}

async fn callback_settings_toggle(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    if state::get_step(ctx, event.sender_id()).await.as_deref() != Some(PANEL_STEP) {
        return Ok(());
    }
    let data = event.data_str();
    let setting_name = data
        .strip_prefix(SETTINGS_TOGGLE_PREFIX)
        .unwrap_or(&data)
        .to_string();
    let Some(settings) = settings_repo::get_settings(db).await else {
        event.answer_alert(tr("admin_settings.not_found", &[])).await?;
        return Ok(());
    };

    let toast = match setting_name.as_str() {
        "api_key_login_mode" => {
            let current = settings
                .get_str("api_key_login_mode")
                .unwrap_or_else(|| "none".into());
            let new_mode = flow_next(&API_KEY_LOGIN_MODE_FLOW, &current, "none");
            settings_repo::update_setting(db, settings.id, &[("api_key_login_mode", Value::from(new_mode))])
                .await;
            tr(
                "settings_menu.api_login_state",
                &[("mode", &get_api_key_login_mode_text(new_mode))],
            )
        }
        "miniapp_mode" => {
            let new_mode = flow_next(&MINIAPP_MODE_FLOW, stored_miniapp_mode(Some(&settings)), "off");
            settings_repo::update_setting(
                db,
                settings.id,
                &[
                    ("miniapp_mode", Value::from(new_mode)),
                    ("miniapp_only_mode", Value::from(new_mode == "only")),
                ],
            )
            .await;
            let mut toast = tr(
                "settings_menu.miniapp_state",
                &[("mode", &get_miniapp_mode_text(Some(new_mode)))],
            );
            if new_mode != "off" && !miniapp_ready(&ctx.app.config.webapp_url) {
                toast.push_str(&tr("admin_settings.miniapp_needs_https", &[]));
            }
            toast
        }
        name => {
            let Some(item) = get_settings_menu_item(Some(name)) else {
                event
                    .answer_alert(tr("admin_settings.item_not_found", &[]))
                    .await?;
                return Ok(());
            };
            let enabled = if name == START_REACTION {
                toggle_start_reaction(ctx).await
            } else {
                let enabled = !settings
                    .get(name)
                    .map_or(item.default, |value| json_truthy(&value));
                let mut updates = vec![(name, Value::Bool(enabled))];
                if name == "pay_mode" && enabled {
                    updates.push(("manual_card_visibility", Value::Null));
                }
                settings_repo::update_setting(db, settings.id, &updates).await;
                enabled
            };
            format!(
                "{}: {}",
                item.label(),
                if enabled {
                    tr("admin_settings.turned_on", &[])
                } else {
                    tr("admin_settings.turned_off", &[])
                }
            )
        }
    };

    event.answer_text(toast).await?;
    let updated = settings_repo::get_settings(db).await;
    edit_settings_menu(
        &event,
        updated,
        get_settings_section_key_for_attr(Some(&setting_name)),
    )
    .await?;
    Ok(())
}

fn keyboard_title(key: &str) -> String {
    button_title(key).unwrap_or(key).to_string()
}

async fn handle_keyboard(event: &CallbackEvent, data: &str) -> anyhow::Result<bool> {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let parts: Vec<&str> = data.split(':').collect();

    if data.starts_with("edit_keyboard:") {
        let button_key = parts.get(1).copied();
        let page = int_part(&parts, 2)?.unwrap_or(1);
        let Some(button_key) = button_key.filter(|key| !key.is_empty()) else {
            event
                .answer_alert(tr("admin_settings.button_key_invalid", &[]))
                .await?;
            return Ok(true);
        };
        let (preview, buttons) = create_keyboard_button_config_view(ctx, button_key, page).await;
        state::set_data(
            ctx,
            user_id,
            "edit_keyboard_msg_id",
            event.message_id().to_string(),
        )
        .await;
        event.edit(preview).buttons(buttons).await?;
        return Ok(true);
    }

    if data.starts_with("keyboard_btn_edit_text:") {
        let button_key = parts.get(1).copied();
        let page = int_part(&parts, 2)?.unwrap_or(1);
        let Some(button_key) = button_key.filter(|key| !key.is_empty()) else {
            event
                .answer_alert(tr("admin_settings.button_key_invalid", &[]))
                .await?;
            return Ok(true);
        };
        let lang = parts
            .get(3)
            .and_then(|raw| language_code(raw))
            .unwrap_or(DEFAULT_LANGUAGE);
        let current_text = keyboard_repo::button_cache(&ctx.app.db)
            .await
            .text(button_key, lang)
            .or_else(|| keyboard_button_default(&ctx.app.i18n, button_key, lang));
        let pretty = keyboard_title(button_key);
        let text = current_text.unwrap_or_else(|| tr("button_editor.not_set", &[]));
        let preview = if lang == DEFAULT_LANGUAGE {
            tr(
                "admin_settings.button_text_prompt",
                &[("pretty", &pretty), ("text", &text)],
            )
        } else {
            tr(
                "admin_settings.button_text_prompt_translation",
                &[("pretty", &pretty), ("text", &escape_html(&text))],
            )
        };
        state::set_step(ctx, user_id, &format!("edit_keyboard:{button_key}:{page}:{lang}")).await;
        state::set_data(
            ctx,
            user_id,
            "edit_keyboard_msg_id",
            event.message_id().to_string(),
        )
        .await;
        event
            .edit(preview)
            .buttons(back_row(format!("edit_keyboard:{button_key}:{page}")))
            .html()
            .await?;
        return Ok(true);
    }

    if data.starts_with("keyboard_btn_color:") {
        if parts.len() < 4 {
            event
                .answer_alert(tr("admin_settings.request_invalid", &[]))
                .await?;
            return Ok(true);
        }
        let button_key = parts[1];
        let page = int_part(&parts, 2)?.unwrap_or(1);
        let style_val = parts[3];
        let (saved, success_msg) = if style_val == "none" {
            let saved = keyboard_repo::set_button(
                &ctx.app.db,
                button_key,
                ButtonUpdate {
                    button_style: Some(""),
                    ..ButtonUpdate::default()
                },
            )
            .await;
            (saved, tr("admin_settings.color_removed", &[]))
        } else {
            let saved = keyboard_repo::set_button(
                &ctx.app.db,
                button_key,
                ButtonUpdate {
                    button_style: Some(style_val),
                    ..ButtonUpdate::default()
                },
            )
            .await;
            (
                saved,
                tr(
                    "admin_settings.color_changed",
                    &[("color", &style_label(Some(style_val)).unwrap_or(style_val))],
                ),
            )
        };
        let text = if saved {
            success_msg
        } else {
            tr("admin_settings.color_failed", &[])
        };
        if saved {
            event.answer_text(text).await?;
        } else {
            event.answer_alert(text).await?;
        }
        let (preview, buttons) = create_keyboard_button_config_view(ctx, button_key, page).await;
        let _ = event.edit(preview).buttons(buttons).await;
        return Ok(true);
    }

    if data.starts_with("keyboard_btn_icon:") {
        let button_key = parts.get(1).copied();
        let page = int_part(&parts, 2)?.unwrap_or(1);
        let Some(button_key) = button_key.filter(|key| !key.is_empty()) else {
            event
                .answer_alert(tr("admin_settings.button_key_invalid", &[]))
                .await?;
            return Ok(true);
        };
        state::set_data(ctx, user_id, "keyboard_btn_key", button_key).await;
        state::set_data(ctx, user_id, "keyboard_btn_page", page.to_string()).await;
        state::set_step(ctx, user_id, "keyboard_btn_set_icon").await;
        event
            .edit(tr("admin_settings.icon_prompt", &[]))
            .buttons(back_row(format!("edit_keyboard:{button_key}:{page}")))
            .await?;
        return Ok(true);
    }

    if data.starts_with("keyboard_btn_icon_clear:") {
        let button_key = parts.get(1).copied();
        let page = int_part(&parts, 2)?.unwrap_or(1);
        let Some(button_key) = button_key.filter(|key| !key.is_empty()) else {
            event
                .answer_alert(tr("admin_settings.button_key_invalid", &[]))
                .await?;
            return Ok(true);
        };
        let saved = keyboard_repo::set_button(
            &ctx.app.db,
            button_key,
            ButtonUpdate {
                clear_icon: true,
                ..ButtonUpdate::default()
            },
        )
        .await;
        if saved {
            event.answer_text(tr("admin_settings.icon_removed", &[])).await?;
        } else {
            event
                .answer_alert(tr("admin_settings.icon_remove_failed", &[]))
                .await?;
        }
        let (preview, buttons) = create_keyboard_button_config_view(ctx, button_key, page).await;
        let _ = event.edit(preview).buttons(buttons).await;
        return Ok(true);
    }

    if data.starts_with("keyboard_page:") {
        let Some(page) = parts.get(1).and_then(|raw| py_int_text(raw)) else {
            tracing::error!("Error in keyboard_page handler: invalid page");
            event.answer_alert(tr("admin_settings.page_failed", &[])).await?;
            return Ok(true);
        };
        let message_text = tr(
            "admin_settings.choose_button",
            &[("page_title", &keyboard_page_title(page))],
        );
        let buttons = create_keyboard_buttons_admin_buttons(ctx, page).await;
        event.edit(message_text).buttons(buttons).await?;
        state::set_data(
            ctx,
            user_id,
            "edit_keyboard_msg_id",
            event.message_id().to_string(),
        )
        .await;
        return Ok(true);
    }
    Ok(false)
}

fn keys_page_text(section: &str, page: i64) -> (String, i64) {
    let info = text_sections().iter().find(|s| s.key == section);
    let total_keys = text_keys_config(section).len() as i64;
    let num_pages = (total_keys + 10 - 1) / 10;
    let page = page.min(num_pages).max(1);
    let text = tr(
        "admin_settings.section_keys",
        &[
            ("icon", &info.and_then(|s| s.icon.as_deref()).unwrap_or_default()),
            ("name", &info.and_then(|s| s.name.as_deref()).unwrap_or_default()),
            ("page", &page),
            ("num_pages", &num_pages),
            ("total_keys", &total_keys),
        ],
    );
    (text, page)
}

async fn handle_text_browse(event: &CallbackEvent, data: &str) -> anyhow::Result<bool> {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let parts: Vec<&str> = data.split(':').collect();

    if data.starts_with("text_sections_page:") {
        let Some(page) = parts.get(1).and_then(|raw| py_int_text(raw)) else {
            tracing::error!("Error in text_sections_page handler: invalid page");
            event
                .answer_alert(tr("admin_settings.sections_failed", &[]))
                .await?;
            return Ok(true);
        };
        let total_sections = text_sections().len() as i64;
        let num_pages = (total_sections + 8 - 1) / 8;
        let page = page.min(num_pages).max(1);
        clear_edit_text_step(event).await;
        state::set_data(ctx, user_id, "text_sections_page", page.to_string()).await;
        let message_text = tr(
            "admin_settings.sections",
            &[("page", &page), ("num_pages", &num_pages)],
        );
        event
            .edit(message_text)
            .buttons(create_text_sections_buttons(page, 8))
            .await?;
        state::set_data(
            ctx,
            user_id,
            "text_management_msg_id",
            event.message_id().to_string(),
        )
        .await;
        return Ok(true);
    }

    if data.starts_with("text_section:") {
        let section = parts.get(1).copied().unwrap_or_default();
        let page = match parts.get(2) {
            Some(raw) => match py_int_text(raw) {
                Some(page) => page,
                None => {
                    tracing::error!("Error in text_section handler: invalid page");
                    event
                        .answer_alert(tr("admin_settings.section_failed", &[]))
                        .await?;
                    return Ok(true);
                }
            },
            None => 1,
        };
        let sections_page = parse_stored_page(&state::get_data(ctx, user_id, "text_sections_page").await);
        if !section_exists(section) {
            event.answer_alert(tr("text_editor.invalid_section", &[])).await?;
            return Ok(true);
        }
        clear_edit_text_step(event).await;
        let (message_text, page) = keys_page_text(section, page);
        event
            .edit(message_text)
            .buttons(create_text_keys_buttons(section, page, 10, sections_page))
            .await?;
        state::set_data(
            ctx,
            user_id,
            "text_management_msg_id",
            event.message_id().to_string(),
        )
        .await;
        return Ok(true);
    }

    if data.starts_with("text_keys_page:") {
        let section = parts.get(1).copied().unwrap_or_default();
        let page = parts.get(2).and_then(|raw| py_int_text(raw));
        let sections_page = match parts.get(3) {
            Some(raw) => py_int_text(raw),
            None => Some(1),
        };
        let (Some(page), Some(sections_page)) = (page, sections_page) else {
            tracing::error!("Error in text_keys_page handler: invalid page");
            event
                .answer_alert(tr("admin_settings.section_page_failed", &[]))
                .await?;
            return Ok(true);
        };
        if !section_exists(section) {
            event.answer_alert(tr("text_editor.invalid_section", &[])).await?;
            return Ok(true);
        }
        clear_edit_text_step(event).await;
        let (message_text, page) = keys_page_text(section, page);
        event
            .edit(message_text)
            .buttons(create_text_keys_buttons(section, page, 10, sections_page))
            .await?;
        return Ok(true);
    }
    Ok(false)
}

async fn handle_edit_text(event: &CallbackEvent, data: &str) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let parts: Vec<&str> = data.split(':').collect();

    if parts.len() == 2 || (parts.len() == 3 && py_isdigit(parts[2])) {
        let key = parts[1];
        let sections_page = digit_part(&parts, 2).unwrap_or(1);
        let Some(entry) = pgb_services::theme::catalog::catalog_entry(key) else {
            event
                .answer_alert(tr("admin_settings.text_key_not_found", &[]))
                .await?;
            return Ok(());
        };
        let placeholder_info = if entry.placeholders.is_empty() {
            tr("admin_settings.no_placeholders", &[])
        } else {
            let list = entry
                .placeholders
                .iter()
                .map(|(ph, desc)| format!("• `{{{ph}}}`: {}", placeholder_desc(desc)))
                .collect::<Vec<_>>()
                .join("\n");
            tr("admin_settings.placeholders", &[("list", &list)])
        };
        state::set_data(ctx, user_id, "text_sections_page", sections_page.to_string()).await;
        let sections_page = parse_stored_page(&state::get_data(ctx, user_id, "text_sections_page").await);
        event
            .edit(tr(
                "admin_settings.choose_language",
                &[("title", &entry.title), ("placeholder_info", &placeholder_info)],
            ))
            .buttons(create_language_select_buttons(
                key,
                sections_page,
                Some(&entry.section),
            ))
            .await?;
        return Ok(());
    }
    if parts.len() >= 3 {
        let key = parts[1];
        let lang_code = parts[2];
        let mut sections_page = digit_part(&parts, 3).unwrap_or(1);
        if parts.len() == 3 {
            sections_page = parse_stored_page(&state::get_data(ctx, user_id, "text_sections_page").await);
        }
        state::set_step(
            ctx,
            user_id,
            &format!("edit_text:{key}:{lang_code}:{sections_page}"),
        )
        .await;
        state::set_data(ctx, user_id, "edit_text_msg_id", event.message_id().to_string()).await;
        state::set_data(ctx, user_id, "text_sections_page", sections_page.to_string()).await;
        let (preview, buttons) = build_edit_text_view(ctx, key, lang_code, sections_page, None).await;
        event.edit(preview).buttons(buttons).html().await?;
    }
    Ok(())
}

fn back_to_section(section_key: Option<&str>, sections_page: i64) -> String {
    match section_key {
        Some(section) => format!("text_section:{section}:1:{sections_page}"),
        None => format!("text_sections_page:{sections_page}"),
    }
}

async fn handle_reset_text(event: &CallbackEvent, parts: &[&str]) -> anyhow::Result<()> {
    let ctx = event.ctx();
    if parts.len() < 3 {
        return Ok(());
    }
    let key = parts[1];
    let lang_code = parts[2];
    let mut sections_page = digit_part(parts, 3).unwrap_or(1);
    if parts.len() == 3 {
        sections_page =
            parse_stored_page(&state::get_data(ctx, event.sender_id(), "text_sections_page").await);
    }
    if bot_texts::delete_text(&ctx.app.db, key, Some(lang_code)).await {
        event
            .answer_text(tr("admin_settings.text_reset_alert", &[]))
            .await?;
        let (_, section_key) = key_title_and_section(key);
        event
            .edit(tr("admin_settings.text_reset", &[]))
            .buttons(back_row(back_to_section(section_key.as_deref(), sections_page)))
            .await?;
    } else {
        event
            .answer_alert(tr("admin_settings.text_reset_failed", &[]))
            .await?;
    }
    Ok(())
}

async fn handle_confirm_save(event: &CallbackEvent, parts: &[&str]) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_id = event.sender_id();
    if parts.len() < 4 {
        return Ok(());
    }
    let key = parts[1];
    let lang_code = parts[2];
    let sections_page = digit_part(parts, 3).unwrap_or(1);

    let pending = state::get_data(ctx, user_id, "pending_text_value").await;
    let pending_text = match &pending {
        Value::Null => None,
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => Some(text.clone()),
        other if !json_truthy(other) => None,
        other => Some(other.to_string()),
    };
    let Some(pending_text) = pending_text else {
        event
            .answer_alert(tr("admin_settings.pending_text_missing", &[]))
            .await?;
        return Ok(());
    };

    let existing = bot_texts::get_bot_text(db, key, Some(lang_code)).await;
    let banner_url = existing.as_ref().and_then(|row| row.banner_url.clone());
    let banner_position = existing.as_ref().and_then(|row| row.banner_position.clone());
    let saved = bot_texts::set_text(
        db,
        key,
        &pending_text,
        Some(lang_code),
        banner_url.as_deref(),
        banner_position.as_deref(),
    )
    .await;

    if saved {
        event
            .answer_text(tr("admin_settings.text_saved_alert", &[]))
            .await?;
        let (preview, buttons) = build_edit_text_view(ctx, key, lang_code, sections_page, None).await;
        event.edit(preview).buttons(buttons).html().await?;
        state::set_step(
            ctx,
            user_id,
            &format!("edit_text:{key}:{lang_code}:{sections_page}"),
        )
        .await;
        state::set_data(ctx, user_id, "edit_text_msg_id", event.message_id().to_string()).await;
    } else {
        event
            .answer_alert(tr("admin_settings.text_save_failed", &[]))
            .await?;
    }
    state::set_data(ctx, user_id, "pending_text_value", "").await;
    Ok(())
}

async fn handle_cancel_save(event: &CallbackEvent, parts: &[&str]) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    if parts.len() < 4 {
        return Ok(());
    }
    let key = parts[1];
    let lang_code = parts[2];
    let sections_page = digit_part(parts, 3).unwrap_or(1);
    event
        .answer_text(tr("admin_settings.text_save_canceled", &[]))
        .await?;
    let (preview, buttons) = build_edit_text_view(ctx, key, lang_code, sections_page, None).await;
    event.edit(preview).buttons(buttons).html().await?;
    state::set_step(
        ctx,
        user_id,
        &format!("edit_text:{key}:{lang_code}:{sections_page}"),
    )
    .await;
    state::set_data(ctx, user_id, "edit_text_msg_id", event.message_id().to_string()).await;
    state::set_data(ctx, user_id, "pending_text_value", "").await;
    Ok(())
}

async fn handle_edit_banner_url(event: &CallbackEvent, parts: &[&str]) -> anyhow::Result<bool> {
    let ctx = event.ctx();
    if parts.len() < 3 {
        return Ok(false);
    }
    let key = parts[1];
    let lang_code = parts[2];
    let sections_page = digit_part(parts, 3).unwrap_or(1);
    let current = bot_texts::get_bot_text(&ctx.app.db, key, Some(lang_code))
        .await
        .and_then(|row| row.banner_url)
        .filter(|url| !url.is_empty())
        .map(|url| tr("admin_settings.banner_current", &[("url", &url)]))
        .unwrap_or_default();
    state::set_step(
        ctx,
        event.sender_id(),
        &format!("edit_banner_url:{key}:{lang_code}:{sections_page}"),
    )
    .await;
    event
        .edit(tr("admin_settings.banner_prompt", &[("current", &current)]))
        .buttons(back_row(format!("edit_text:{key}:{lang_code}:{sections_page}")))
        .html()
        .await?;
    Ok(true)
}

async fn handle_banner_position(event: &CallbackEvent, parts: &[&str]) -> anyhow::Result<bool> {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    if parts.len() < 4 {
        return Ok(false);
    }
    let key = parts[1];
    let lang_code = parts[2];
    let position = parts[3];
    let sections_page = digit_part(parts, 4).unwrap_or(1);
    match bot_texts::get_bot_text(db, key, Some(lang_code)).await {
        Some(row) => {
            let success = bot_texts::set_banner(
                db,
                key,
                row.banner_url.as_deref(),
                Some(position),
                Some(lang_code),
            )
            .await;
            if success {
                event.answer_text(tr("admin_settings.banner_moved", &[])).await?;
                let (preview, buttons) = build_edit_text_view(ctx, key, lang_code, sections_page, None).await;
                event.edit(preview).buttons(buttons).html().await?;
            } else {
                event
                    .answer_alert(tr("admin_settings.banner_move_failed", &[]))
                    .await?;
            }
        }
        None => {
            event.answer_alert(tr("admin_settings.text_missing", &[])).await?;
        }
    }
    Ok(true)
}

async fn callback_settings_admin(event: CallbackEvent) -> HandlerResult {
    let data = event.data_str();
    let parts: Vec<&str> = data.split(':').collect();

    if handle_keyboard(&event, &data).await? || handle_text_browse(&event, &data).await? {
        return Ok(());
    }
    if data.starts_with("edit_text:") {
        if parts.len() == 2 || parts.len() >= 3 {
            handle_edit_text(&event, &data).await?;
            return Ok(());
        }
    } else if data.starts_with("reset_text:") {
        handle_reset_text(&event, &parts).await?;
        return Ok(());
    } else if data.starts_with("confirm_save_text:") {
        handle_confirm_save(&event, &parts).await?;
        return Ok(());
    } else if data.starts_with("cancel_save_text:") {
        handle_cancel_save(&event, &parts).await?;
        return Ok(());
    } else if data.starts_with("edit_banner_url:") {
        if handle_edit_banner_url(&event, &parts).await? {
            return Ok(());
        }
    } else if data.starts_with("set_banner_position:") && handle_banner_position(&event, &parts).await? {
        return Ok(());
    }
    stop_propagation()
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(
        CallbackFilter::new()
            .pattern(SETTINGS_MENU_PATTERN)
            .func_sync(|event| event.bot().is_admin(event.sender_id())),
        callback_settings_menu_page,
    )?;
    kenzo.on_callback(
        CallbackFilter::new().func_sync(|event| {
            event.bot().is_admin(event.sender_id()) && event.data_str().starts_with(SETTINGS_TOGGLE_PREFIX)
        }),
        callback_settings_toggle,
    )?;
    kenzo.on_callback(
        CallbackFilter::new().func_sync(|event| {
            if !event.bot().is_admin(event.sender_id()) {
                return false;
            }
            let data = event.data_str();
            SETTINGS_CALLBACK_PREFIXES
                .iter()
                .any(|prefix| data.starts_with(prefix))
        }),
        callback_settings_admin,
    )?;
    Ok(())
}
