use crate::keyboards::registry::is_menu_button;
use std::sync::Arc;

use pgb_core::i18n::{current_language, language_label, tr};
use pgb_domain::db::{SqlValue, json_truthy};
use pgb_domain::language::can_choose;
use pgb_domain::models::User;
use pgb_domain::repo::user::{read_user, update_user};
use pgb_domain::repo::{services, settings};
use pgb_domain::texts::{default_bot_text, get_bot_text};
use pgb_services::billing::media::create_qr_code;
use pgb_services::billing::user_state::{get_step, set_step};
use pgb_telegram::FileSource;

use crate::framework::{
    AnyEvent, CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter,
    stop_propagation,
};
use crate::keyboards::common::is_keyboard_config_step;
use crate::keyboards::home::{bhome_buttons, home_back_button};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::keyboards::user_settings::{
    create_buttons_row_count, create_buttons_row_size, create_buttons_user_settings,
};
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::PluginContext;
use crate::plugins::user::{offline_callback, user_lang};
use crate::shared::guards::language_gate::{LANGUAGE_BACK, LANGUAGE_MENU};
use crate::shared::utils::media::Respond;
use crate::shared::utils::rate_limit::{DEFAULT_DEBOUNCE_SECONDS, debounce_callback};
use pgb_services::Ctx;

pub const MODULE_NAME: &str = "user.settings";
pub const MODULE_DESCRIPTION: &str = "User advanced display settings";

const QR_MAX_CHARS: usize = 512;

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_message(
        MessageFilter::new().incoming().func(advanced_settings_filter),
        bot_is_offline(advanced_settings_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(qr_text_message_filter),
        bot_is_offline(qr_text_message_handler),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern(r"^user_setting\..*"),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, offline_callback(callback_user_settings)),
    )?;
    Ok(())
}

async fn advanced_settings_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    let ctx = event.ctx();
    let step = get_step(ctx, event.sender_id_opt().unwrap_or_default()).await;
    if step.as_deref() == Some("ban") || is_keyboard_config_step(step.as_deref()) {
        return false;
    }
    is_menu_button(&ctx.app.db, "bt.menu_advanced_settings", event.text()).await
}

pub async fn advanced_settings_handler<E: Respond + EventCommon>(event: E) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let lang = user_lang(ctx, user_id).await;
    let setting = settings::get_settings(&ctx.app.db).await;
    let enabled = setting
        .as_deref()
        .is_none_or(|s| s.get("advanced_settings_mode").is_none_or(|v| json_truthy(&v)));
    if !enabled {
        event.respond_with(&tr("user_settings.disabled", &[])).await?;
        return stop_propagation();
    }

    let user = read_user(&ctx.app.db, user_id).await?;
    let buttons = match &user {
        Some(user) => settings_rows(ctx, user).await,
        None => Vec::new(),
    };
    let adv_text = intro_text(ctx, lang).await;
    match event.to_any() {
        AnyEvent::Callback(callback) => {
            let mut buttons = buttons;
            buttons.push(vec![home_back_button()]);
            if callback
                .edit(&adv_text)
                .buttons(buttons.clone())
                .send()
                .await
                .is_err()
            {
                callback.respond(&adv_text).buttons(buttons).await?;
            }
        }
        _ => {
            event.respond_with(&adv_text).buttons(buttons).await?;
        }
    }
    set_step(ctx, user_id, "advanced_settings").await;
    stop_propagation()
}

async fn qr_text_message_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    let step = get_step(event.ctx(), event.sender_id()).await;
    if step.as_deref() != Some("qr_text") {
        return false;
    }
    !event.text().trim().is_empty()
}

async fn qr_text_message_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let msg = event.text().to_string();
    if msg.chars().count() > QR_MAX_CHARS {
        event.respond(tr("user_settings.qr_too_long", &[])).await?;
    } else {
        let png = create_qr_code(&msg)?;
        event
            .respond(tr("user_settings.qr_done", &[]))
            .file(FileSource::Bytes {
                name: Some(format!("qr_{user_id}.png")),
                data: Arc::new(png),
            })
            .await?;
    }
    let user = read_user(&ctx.app.db, user_id).await?;
    let buttons = match &user {
        Some(user) => settings_rows(ctx, user).await,
        None => Vec::new(),
    };
    event
        .respond(tr("user_settings.title", &[]))
        .buttons(buttons)
        .await?;
    set_step(ctx, user_id, "advanced_settings").await;
    stop_propagation()
}

async fn intro_text(ctx: &Ctx, lang: &str) -> String {
    let default = default_bot_text(&ctx.app.i18n, "advanced_settings_intro", None).unwrap_or_default();
    get_bot_text(&ctx.app.db, "advanced_settings_intro", &default, Some(lang)).await
}

async fn settings_rows(ctx: &Ctx, user: &User) -> InlineRows {
    let mut rows = create_buttons_user_settings(user);
    let settings = settings::get_settings(&ctx.app.db).await;
    if can_choose(&ctx.app, user.id, settings.as_deref()) {
        let name = language_label(current_language());
        rows.insert(
            0,
            vec![InlineButton::inline(
                tr("language.settings_button", &[("language", &name)]),
                LANGUAGE_MENU,
            )],
        );
    }
    rows
}

fn parse_option(data: &str, prefix: &str) -> Option<i64> {
    data.strip_prefix(prefix)?.rsplit('.').next()?.parse().ok()
}

async fn callback_user_settings(event: CallbackEvent) -> HandlerResult {
    let data = event.data_str();
    let user_id = event.sender_id();
    let ctx = event.ctx().clone();
    let db = &ctx.app.db;
    let user: Option<User> = read_user(db, user_id).await?;
    if data == LANGUAGE_BACK {
        let rows = match &user {
            Some(user) => settings_rows(&ctx, user).await,
            None => Vec::new(),
        };
        event
            .edit(intro_text(&ctx, current_language()).await)
            .buttons(rows)
            .send()
            .await?;
        return Ok(());
    }
    let has_service = services::has_active_service(db, user_id).await;
    if data != "user_setting.back" && !has_service {
        event
            .answer_alert(tr("user_settings.no_service", &[]))
            .send()
            .await?;
        return Ok(());
    }
    let Some(user) = user else {
        return Ok(());
    };

    match data.as_str() {
        "user_setting.back" => {
            set_step(&ctx, user_id, "home").await;
            let markup = bhome_buttons(&ctx, user_id).await?;
            event
                .edit(tr("user_settings.closed", &[]))
                .buttons(markup)
                .send()
                .await?;
            return Ok(());
        }
        "user_setting.show_volume" => {
            update_user(
                db,
                user_id,
                vec![("show_volume", SqlValue::from(!user.show_volume))],
            )
            .await?;
        }
        "user_setting.show_panel" => {
            update_user(
                db,
                user_id,
                vec![("show_panel", SqlValue::from(!user.show_panel))],
            )
            .await?;
        }
        "user_setting.show_service_word" => {
            update_user(
                db,
                user_id,
                vec![("show_service_word", SqlValue::from(!user.show_service_word))],
            )
            .await?;
        }
        "user_setting.show_config_name" => {
            update_user(
                db,
                user_id,
                vec![("show_config_name", SqlValue::from(!user.show_config_name))],
            )
            .await?;
        }
        "user_setting.row_size_menu" => {
            let buttons = create_buttons_row_size(user.service_buttons_per_row.max(1));
            event
                .edit(tr("user_settings.choose_row_size", &[]))
                .buttons(buttons)
                .send()
                .await?;
            return Ok(());
        }
        "user_setting.row_count_menu" => {
            let buttons = create_buttons_row_count(user.service_button_rows.max(1));
            event
                .edit(tr("user_settings.choose_row_count", &[]))
                .buttons(buttons)
                .send()
                .await?;
            return Ok(());
        }
        "user_setting.qr_text" => {
            set_step(&ctx, user_id, "qr_text").await;
            event
                .edit(tr("user_settings.qr_prompt", &[]))
                .buttons(vec![vec![InlineButton::inline(
                    tr("user_settings.back", &[]),
                    "user_setting.qr_text.back",
                )]])
                .send()
                .await?;
            return Ok(());
        }
        "user_setting.qr_text.back" => {
            set_step(&ctx, user_id, "advanced_settings").await;
            event
                .edit(tr("user_settings.display", &[]))
                .buttons(settings_rows(&ctx, &user).await)
                .send()
                .await?;
            return Ok(());
        }
        other if other.starts_with("user_setting.row_size.") => {
            if other.ends_with("back") {
                event
                    .edit(tr("user_settings.display", &[]))
                    .buttons(settings_rows(&ctx, &user).await)
                    .send()
                    .await?;
                return Ok(());
            }
            if let Some(value) = parse_option(other, "user_setting.row_size.")
                && (1..=8).contains(&value)
            {
                update_user(
                    db,
                    user_id,
                    vec![("service_buttons_per_row", SqlValue::from(value))],
                )
                .await?;
            }
        }
        other if other.starts_with("user_setting.row_count.") => {
            if other.ends_with("back") {
                event
                    .edit(tr("user_settings.display", &[]))
                    .buttons(settings_rows(&ctx, &user).await)
                    .send()
                    .await?;
                return Ok(());
            }
            if let Some(value) = parse_option(other, "user_setting.row_count.")
                && (1..=20).contains(&value)
            {
                update_user(db, user_id, vec![("service_button_rows", SqlValue::from(value))]).await?;
            }
        }
        _ => {}
    }

    let user = read_user(db, user_id).await?;
    let buttons = match &user {
        Some(user) => settings_rows(&ctx, user).await,
        None => Vec::new(),
    };
    event
        .edit(tr("user_settings.display", &[]))
        .buttons(buttons)
        .send()
        .await?;
    Ok(())
}
