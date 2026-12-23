use pgb_core::i18n::{I18n, is_text, tr};
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::log_channels;
use pgb_services::Ctx;
use pgb_telegram::format::pystr::{decimal_value, py_int_str};
use serde_json::Value;

use super::keyboards::{back_button, back_to_management_button, main_menu_buttons};
use super::service::get_log_language;
use super::states::{
    ALL_LOG_TYPES, LOG_INPUT_STEP_PREFIXES, LOG_MANAGEMENT_STEP, SET_ALL_LOG_TYPE, SET_LOG_CHANNEL_PREFIX,
    SET_LOG_SUPERGROUP_PREFIX, SET_LOG_TOPIC_PREFIX, SUPERGROUP_CHAT_ID_KEY,
};
use super::texts;
use crate::framework::{
    EventCommon, HandlerResult, MessageEvent, MessageFilter, SendBuilder, stop_propagation,
};
use crate::plugins::PluginContext;
use crate::shared::utils::channels::parse_telegram_message_link;
use crate::state;

fn log_types_for(log_type: &str) -> Vec<String> {
    if log_type == SET_ALL_LOG_TYPE {
        return ALL_LOG_TYPES.iter().map(|key| key.to_string()).collect();
    }
    vec![log_type.to_string()]
}

async fn save_log_destination(
    ctx: &Ctx,
    log_type: &str,
    destination_type: &str,
    chat_id: i64,
    topic_id: Option<i64>,
) -> anyhow::Result<()> {
    for item_type in log_types_for(log_type) {
        let description = if destination_type == "channel" {
            I18n::global().t(
                "admin_log_channels.channel_description",
                None,
                &[("item_type", &item_type)],
            )
        } else {
            I18n::global().t(
                "admin_log_channels.supergroup_description",
                None,
                &[("item_type", &item_type)],
            )
        };
        log_channels::create_or_update_log_channel(
            &ctx.app.db,
            &item_type,
            destination_type,
            chat_id,
            topic_id,
            Some(&description),
            true,
        )
        .await?;
    }
    Ok(())
}

async fn send_test_message(
    ctx: &Ctx,
    log_type: &str,
    chat_id: i64,
    topic_id: Option<i64>,
) -> anyhow::Result<()> {
    let message = if log_type == SET_ALL_LOG_TYPE {
        texts::test_all_success_text()
    } else {
        texts::test_success_text(log_type)
    };
    let builder = SendBuilder::new(ctx.tg.clone(), chat_id, message);
    match topic_id {
        Some(topic_id) => {
            builder.reply_to(Some(i32::try_from(topic_id)?)).await?;
        }
        None => {
            builder.await?;
        }
    }
    Ok(())
}

fn is_signed_digits(msg: &str) -> bool {
    let rest = msg.trim_start_matches('-');
    !rest.is_empty() && rest.chars().all(|ch| decimal_value(ch as u32).is_some())
}

fn parse_int(text: &str) -> anyhow::Result<i64> {
    py_int_str(text).ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: '{text}'"))
}

fn value_text(value: Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => Some(text),
        other => Some(other.to_string()),
    }
}

async fn message_filter(event: MessageEvent) -> bool {
    let msg = py_strip(event.text());
    if is_text("admin_menu.log_channels", msg) {
        return true;
    }
    let step = state::get_step(event.ctx(), event.sender_id())
        .await
        .unwrap_or_default();
    LOG_INPUT_STEP_PREFIXES
        .iter()
        .any(|prefix| step.starts_with(prefix))
        && !msg.is_empty()
}

async fn handle_channel_step(event: &MessageEvent, step: &str, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    if !is_signed_digits(msg) {
        event.respond(tr("admin_log_channels.invalid_id", &[])).await?;
        return Ok(());
    }
    let log_type = step.replace(SET_LOG_CHANNEL_PREFIX, "");
    let chat_id = parse_int(msg)?;
    save_log_destination(ctx, &log_type, "channel", chat_id, None).await?;
    match send_test_message(ctx, &log_type, chat_id, None).await {
        Ok(()) => {
            event
                .respond(texts::channel_configured_text(&log_type, chat_id))
                .buttons(back_to_management_button())
                .await?;
            state::set_step(ctx, event.sender_id(), LOG_MANAGEMENT_STEP).await;
        }
        Err(err) => {
            event
                .respond(texts::channel_test_error_text(&err))
                .buttons(back_button())
                .await?;
        }
    }
    Ok(())
}

async fn handle_supergroup_step(event: &MessageEvent, step: &str, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let log_type = step.replace(SET_LOG_SUPERGROUP_PREFIX, "");
    if let Some((chat_id, topic_id)) = parse_telegram_message_link(msg) {
        match save_log_destination(ctx, &log_type, "supergroup", chat_id, Some(topic_id)).await {
            Ok(()) => {
                match send_test_message(ctx, &log_type, chat_id, Some(topic_id)).await {
                    Ok(()) => {
                        event
                            .respond(texts::supergroup_configured_text(&log_type, &chat_id, &topic_id))
                            .buttons(back_to_management_button())
                            .await?;
                    }
                    Err(err) => {
                        event
                            .respond(texts::supergroup_configured_warning_text(
                                &log_type, chat_id, topic_id, &err,
                            ))
                            .buttons(back_to_management_button())
                            .await?;
                    }
                }
                state::set_step(ctx, user_id, LOG_MANAGEMENT_STEP).await;
            }
            Err(err) => {
                event
                    .respond(texts::log_setup_error_text(&err))
                    .buttons(back_button())
                    .await?;
            }
        }
    } else if is_signed_digits(msg) {
        let chat_id = parse_int(msg)?;
        state::set_step(ctx, user_id, &format!("{SET_LOG_TOPIC_PREFIX}{log_type}")).await;
        state::set_data(ctx, user_id, SUPERGROUP_CHAT_ID_KEY, chat_id).await;
        event
            .respond(texts::topic_prompt_text(&log_type))
            .buttons(back_button())
            .await?;
    } else {
        event
            .respond(tr("admin_log_channels.invalid_group_or_topic", &[]))
            .buttons(back_button())
            .await?;
    }
    Ok(())
}

async fn finish_topic_setup(ctx: &Ctx, log_type: &str, chat_id: &str, topic_id: i64) -> anyhow::Result<i64> {
    let chat_id = parse_int(chat_id)?;
    save_log_destination(ctx, log_type, "supergroup", chat_id, Some(topic_id)).await?;
    if let Err(topic_error) = send_test_message(ctx, log_type, chat_id, Some(topic_id)).await {
        tracing::warn!("Failed to send to topic {topic_id}: {topic_error}");
        SendBuilder::new(
            ctx.tg.clone(),
            chat_id,
            texts::topic_test_fallback_text(topic_id, log_type),
        )
        .await?;
    }
    Ok(chat_id)
}

async fn handle_topic_step(event: &MessageEvent, step: &str, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let log_type = step.replace(SET_LOG_TOPIC_PREFIX, "");
    let stored = value_text(state::get_data(ctx, user_id, SUPERGROUP_CHAT_ID_KEY).await);
    let (chat_id, topic_id) = if let Some((chat_id_from_link, topic_id)) = parse_telegram_message_link(msg) {
        (stored.or_else(|| Some(chat_id_from_link.to_string())), topic_id)
    } else if is_signed_digits(msg) {
        (stored, parse_int(msg)?)
    } else {
        event
            .respond(tr("admin_log_channels.invalid_topic", &[]))
            .buttons(back_button())
            .await?;
        return Ok(());
    };

    let Some(chat_id) = chat_id else {
        event
            .respond(tr("admin_log_channels.missing_chat_id", &[]))
            .buttons(back_button())
            .await?;
        return Ok(());
    };

    match finish_topic_setup(ctx, &log_type, &chat_id, topic_id).await {
        Ok(_) => {
            state::clear_user(ctx, user_id).await;
            event
                .respond(texts::supergroup_configured_text(&log_type, &chat_id, &topic_id))
                .buttons(back_to_management_button())
                .await?;
            state::set_step(ctx, user_id, LOG_MANAGEMENT_STEP).await;
        }
        Err(err) => {
            event
                .respond(texts::log_setup_error_text(&err))
                .buttons(back_button())
                .await?;
        }
    }
    Ok(())
}

async fn message_handler_log_admin(event: MessageEvent) -> HandlerResult {
    let msg = py_strip(event.text()).to_string();
    let step = state::get_step(event.ctx(), event.sender_id())
        .await
        .unwrap_or_default();

    if is_text("admin_menu.log_channels", &msg) {
        state::set_step(event.ctx(), event.sender_id(), LOG_MANAGEMENT_STEP).await;
        event
            .respond(tr("admin_log_channels.menu", &[]))
            .buttons(main_menu_buttons(get_log_language(event.ctx()).await))
            .await?;
        return stop_propagation();
    }

    if msg.is_empty() {
        return Ok(());
    }

    if step.starts_with(SET_LOG_CHANNEL_PREFIX) {
        handle_channel_step(&event, &step, &msg).await?;
        return stop_propagation();
    }
    if step.starts_with(SET_LOG_SUPERGROUP_PREFIX) {
        handle_supergroup_step(&event, &step, &msg).await?;
        return stop_propagation();
    }
    if step.starts_with(SET_LOG_TOPIC_PREFIX) {
        handle_topic_step(&event, &step, &msg).await?;
        return stop_propagation();
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .from_users(admins)
            .func(message_filter),
        message_handler_log_admin,
    )?;
    Ok(())
}
