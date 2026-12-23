use grammers_tl_types as tl;
use pgb_core::i18n::{I18n, is_text, tr};
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::channels;
use pgb_services::Ctx;
use serde_json::Value;

use super::{keyboards, states, texts};
use crate::framework::{
    ChatActionEvent, ChatActionFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter, SendBuilder,
    stop_propagation,
};
use crate::plugins::PluginContext;
use crate::shared::guards::channel_gate::bump_channel_gate_generation;
use crate::shared::utils::channels::{
    LockChannel, botapi_create_invite_link, check_bot_channel_access, get_channel_entity,
    parse_telegram_message_link, resolve_lock_channel_from_input,
};
use crate::state;

const LOCK_INVITE_NAME: &str = "KK Lock";

fn value_text(value: Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => Some(text),
        other => Some(other.to_string()),
    }
}

fn error_text(error: Option<String>) -> String {
    error.unwrap_or_else(|| "None".to_string())
}

async fn message_handler_channel_lock(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx();
    if state::get_step(ctx, event.sender_id()).await.as_deref() != Some(states::PANEL_STEP) {
        return Ok(());
    }
    tracing::info!("message_handler_channel_lock");
    let channels = channels::get_all_channels(&ctx.app.db).await?;
    event
        .respond(texts::main_menu_text(channels.len()))
        .buttons(keyboards::main_menu_buttons())
        .await?;
    Ok(())
}

enum Resolved {
    Channel(LockChannel),
    Done,
}

async fn resolve_forward(
    event: &MessageEvent,
    header: &tl::types::MessageFwdHeader,
) -> anyhow::Result<Resolved> {
    let ctx = event.ctx();
    let mut entity = None;
    let mut channel_id = None;
    if let Some(tl::enums::Peer::Channel(peer)) = &header.from_id {
        let marked = format!("-100{}", peer.channel_id).parse::<i64>()?;
        channel_id = Some(marked);
        match get_channel_entity(ctx, marked).await {
            Ok(found) => entity = found,
            Err(err) => tracing::error!("Error getting entity from from_id: {err}"),
        }
    }
    let Some(entity) = entity else {
        event
            .respond(tr("admin_channel_lock.forward_not_channel", &[]))
            .await?;
        return Ok(Resolved::Done);
    };
    let channel_id = channel_id.unwrap_or(entity.peer_id);
    let title = if entity.title.is_empty() {
        I18n::global().t("admin_channel_lock.untitled", None, &[])
    } else {
        entity.title.clone()
    };
    if let Some(username) = entity.username.filter(|name| !name.is_empty()) {
        return Ok(Resolved::Channel(LockChannel {
            id: channel_id,
            title,
            link: format!("https://t.me/{username}"),
        }));
    }
    let (has_access, access_error) = check_bot_channel_access(ctx, channel_id).await;
    if !has_access {
        event
            .respond(texts::bot_no_access_text(&error_text(access_error), true))
            .await?;
        return Ok(Resolved::Done);
    }
    let (invite_link, invite_error) = botapi_create_invite_link(ctx, channel_id, LOCK_INVITE_NAME).await;
    let Some(link) = invite_link else {
        event
            .respond(texts::invite_link_error_text(&error_text(invite_error)))
            .await?;
        return Ok(Resolved::Done);
    };
    Ok(Resolved::Channel(LockChannel {
        id: channel_id,
        title,
        link,
    }))
}

async fn resolve_message_link(event: &MessageEvent, chat_id: i64) -> anyhow::Result<Option<Resolved>> {
    let ctx = event.ctx();
    let entity = get_channel_entity(ctx, chat_id).await?;
    let Some(entity) = entity else {
        return Ok(None);
    };
    let title = if entity.title.is_empty() {
        I18n::global().t("admin_channel_lock.private_channel", None, &[])
    } else {
        entity.title
    };
    let (has_access, access_error) = check_bot_channel_access(ctx, chat_id).await;
    if !has_access {
        event
            .respond(texts::bot_no_access_text(&error_text(access_error), false))
            .await?;
        return Ok(Some(Resolved::Done));
    }
    let (invite_link, invite_error) = botapi_create_invite_link(ctx, chat_id, LOCK_INVITE_NAME).await;
    let Some(link) = invite_link else {
        event
            .respond(texts::invite_link_error_simple_text(&error_text(invite_error)))
            .await?;
        return Ok(Some(Resolved::Done));
    };
    Ok(Some(Resolved::Channel(LockChannel {
        id: chat_id,
        title,
        link,
    })))
}

async fn message_handler_add_channel(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx();
    let user_id = event.sender_id();
    if state::get_step(ctx, user_id).await.as_deref() != Some(states::LOCK_ADD_CHANNEL_STEP) {
        return Ok(());
    }

    let msg = event.text().to_string();
    let mut channel_info: Option<LockChannel> = None;
    let mut error_msg: Option<String> = None;

    if let Some(header) = event.fwd_from() {
        match resolve_forward(&event, header).await {
            Ok(Resolved::Channel(info)) => channel_info = Some(info),
            Ok(Resolved::Done) => return Ok(()),
            Err(err) => {
                tracing::error!("Error processing forwarded message: {err}");
                event.respond(texts::forward_process_error_text(&err)).await?;
                return Ok(());
            }
        }
    } else if !msg.is_empty() {
        if let Some((chat_id, _topic_id)) = parse_telegram_message_link(&msg) {
            match resolve_message_link(&event, chat_id).await {
                Ok(Some(Resolved::Channel(info))) => channel_info = Some(info),
                Ok(Some(Resolved::Done)) => return Ok(()),
                Ok(None) => {}
                Err(err) => {
                    tracing::error!("Error resolving channel from message link: {err}");
                    event.respond(texts::channel_resolve_error_text(&err)).await?;
                    return Ok(());
                }
            }
        } else {
            let (resolved, error) = resolve_lock_channel_from_input(ctx, &msg).await;
            error_msg = error;
            if let Some(mut info) = resolved {
                let (has_access, access_error) = check_bot_channel_access(ctx, info.id).await;
                if !has_access {
                    event
                        .respond(texts::bot_no_access_text(&error_text(access_error), false))
                        .await?;
                    return Ok(());
                }
                let link = info.link.clone();
                let is_public = link.starts_with("https://t.me/")
                    && !(link.starts_with("https://t.me/c/")
                        || link.starts_with("https://t.me/+")
                        || link.starts_with("https://t.me/joinchat/"));
                if !is_public {
                    match botapi_create_invite_link(ctx, info.id, LOCK_INVITE_NAME).await {
                        (Some(invite_link), _) => info.link = invite_link,
                        (None, invite_error) => {
                            event
                                .respond(texts::invite_link_warning_text(
                                    &error_text(invite_error),
                                    &info.link,
                                ))
                                .await?;
                        }
                    }
                }
                channel_info = Some(info);
            }
        }
    } else {
        event
            .respond(tr("admin_channel_lock.input_required", &[]))
            .await?;
        return Ok(());
    }

    let Some(info) = channel_info else {
        let error_display = error_msg
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| tr("admin_channel_lock.unknown_error", &[]));
        event
            .respond(texts::channel_not_found_text(&error_display))
            .await?;
        return Ok(());
    };

    let saved: anyhow::Result<()> = async {
        if channels::add_or_update_channel(&ctx.app.db, info.id, &info.link, &info.title).await {
            bump_channel_gate_generation(ctx).await;
        }
        state::set_step(ctx, user_id, states::PANEL_STEP).await;
        state::clear_user(ctx, user_id).await;
        event
            .respond(texts::add_channel_success_text(&info))
            .buttons(keyboards::channel_detail_buttons(&info))
            .await?;
        Ok(())
    }
    .await;
    if let Err(err) = saved {
        tracing::error!("Error saving channel: {err}");
        event.respond(texts::save_channel_error_text(&err)).await?;
    }
    Ok(())
}

async fn edit_channel_field(event: &MessageEvent, msg: &str, edit_link: bool) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let raw_id = value_text(state::get_data(ctx, user_id, states::LOCK_EDIT_CHANNEL_ID_KEY).await);
    let Some(raw_id) = raw_id else {
        event
            .respond(tr("admin_channel_lock.edit_id_missing", &[]))
            .await?;
        state::set_step(ctx, user_id, states::PANEL_STEP).await;
        state::clear_user(ctx, user_id).await;
        return Ok(());
    };
    let channel_id: i64 = raw_id.trim().parse()?;
    let Some(channel) = channels::get_channel(&ctx.app.db, channel_id).await? else {
        event
            .respond(tr("admin_channel_lock.edit_info_missing", &[]))
            .await?;
        state::set_step(ctx, user_id, states::PANEL_STEP).await;
        state::clear_user(ctx, user_id).await;
        return Ok(());
    };
    let (title, link, text) = if edit_link {
        let title = channel.title;
        let text = texts::edit_link_success_text(channel_id, &title, msg);
        (title, msg.to_string(), text)
    } else {
        let link = channel.link;
        let text = texts::edit_title_success_text(channel_id, msg, &link);
        (msg.to_string(), link, text)
    };
    if channels::add_or_update_channel(&ctx.app.db, channel_id, &link, &title).await {
        bump_channel_gate_generation(ctx).await;
    }
    state::set_step(ctx, user_id, states::PANEL_STEP).await;
    state::clear_user(ctx, user_id).await;
    let info = LockChannel {
        id: channel_id,
        title,
        link,
    };
    event
        .respond(text)
        .buttons(keyboards::channel_detail_buttons(&info))
        .await?;
    Ok(())
}

async fn message_handler_edit_channel(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let msg = event.text().to_string();
    let step = state::get_step(event.ctx(), event.sender_id()).await;
    if msg.is_empty() {
        return Ok(());
    }
    match step.as_deref() {
        Some(states::LOCK_EDIT_LINK_STEP) => edit_channel_field(&event, &msg, true).await,
        Some(states::LOCK_EDIT_TITLE_STEP) => edit_channel_field(&event, &msg, false).await,
        _ => Ok(()),
    }
}

async fn legacy_filter(event: MessageEvent) -> bool {
    if !event.is_private() {
        return false;
    }
    let msg = py_strip(event.text());
    if is_text("admin_channel_lock.legacy_add_button", msg) {
        return true;
    }
    let step = state::get_step(event.ctx(), event.sender_id())
        .await
        .unwrap_or_default();
    states::LEGACY_CHANNEL_LOCK_STEPS.contains(&step.as_str()) && !msg.is_empty()
}

fn send_to(ctx: &Ctx, chat: i64, text: impl Into<String>) -> SendBuilder {
    SendBuilder::new(ctx.tg.clone(), chat, text)
}

async fn message_handler_legacy_channel_lock(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let msg = py_strip(event.text()).to_string();
    let step = state::get_step(ctx, user_id).await.unwrap_or_default();

    if is_text("admin_channel_lock.legacy_add_button", &msg) {
        state::set_step(ctx, user_id, states::LEGACY_ADD_CHANNEL_STEP).await;
        send_to(ctx, user_id, tr("admin_channel_lock.legacy_id_prompt", &[])).await?;
        return stop_propagation();
    }
    if msg.is_empty() {
        return Ok(());
    }

    if step == states::LEGACY_ADD_CHANNEL_STEP {
        state::set_step(ctx, user_id, states::LEGACY_WAITING_FOR_LINK_STEP).await;
        state::set_data(ctx, user_id, states::LEGACY_WAITING_FOR_ID_KEY, msg.as_str()).await;
        send_to(ctx, user_id, tr("admin_channel_lock.legacy_link_prompt", &[])).await?;
        return stop_propagation();
    }

    if step == states::LEGACY_WAITING_FOR_LINK_STEP {
        state::set_step(ctx, user_id, states::LEGACY_WAITING_FOR_TITLE_STEP).await;
        state::set_data(ctx, user_id, states::LEGACY_WAITING_FOR_LINK_KEY, msg.as_str()).await;
        send_to(ctx, user_id, tr("admin_channel_lock.legacy_title_prompt", &[])).await?;
        return stop_propagation();
    }

    if step == states::LEGACY_WAITING_FOR_TITLE_STEP {
        state::set_data(ctx, user_id, states::LEGACY_WAITING_FOR_TITLE_KEY, msg.as_str()).await;
        let channel_id = value_text(state::get_data(ctx, user_id, states::LEGACY_WAITING_FOR_ID_KEY).await)
            .unwrap_or_default();
        let channel_link =
            value_text(state::get_data(ctx, user_id, states::LEGACY_WAITING_FOR_LINK_KEY).await)
                .unwrap_or_default();
        let channel_name =
            value_text(state::get_data(ctx, user_id, states::LEGACY_WAITING_FOR_TITLE_KEY).await)
                .unwrap_or_default();
        state::set_step(ctx, user_id, states::PANEL_STEP).await;

        match channel_id.trim().parse::<i64>() {
            Ok(id) => {
                if channels::add_or_update_channel(&ctx.app.db, id, &channel_link, &channel_name).await {
                    bump_channel_gate_generation(ctx).await;
                }
            }
            Err(_) => tracing::error!("Channel DB commit failed channel_id={channel_id}"),
        }
        send_to(
            ctx,
            user_id,
            texts::legacy_channel_added_text(&channel_id, &channel_link, &channel_name),
        )
        .await?;
        state::clear_user(ctx, user_id).await;
        return stop_propagation();
    }

    if step == states::LEGACY_EDIT_CHANNEL_TITLE_STEP {
        state::set_data(ctx, user_id, states::LEGACY_CHANNEL_NEW_TITLE_KEY, msg.as_str()).await;
        state::set_step(ctx, user_id, states::LEGACY_EDIT_CHANNEL_LINK_STEP).await;
        event
            .respond(tr("admin_channel_lock.legacy_new_link_prompt", &[]))
            .await?;
        return stop_propagation();
    }

    if step == states::LEGACY_EDIT_CHANNEL_LINK_STEP {
        let ch_id = value_text(state::get_data(ctx, user_id, states::LEGACY_CHANNEL_EDIT_ID_KEY).await)
            .ok_or_else(|| anyhow::anyhow!("int() argument must be a string, not 'NoneType'"))?;
        let ch_id: i64 = ch_id.trim().parse()?;
        let title = value_text(state::get_data(ctx, user_id, states::LEGACY_CHANNEL_NEW_TITLE_KEY).await)
            .unwrap_or_default();
        if channels::add_or_update_channel(&ctx.app.db, ch_id, &msg, &title).await {
            bump_channel_gate_generation(ctx).await;
        }
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, states::PANEL_STEP).await;
        event
            .respond(tr("admin_channel_lock.legacy_updated", &[]))
            .await?;
        return stop_propagation();
    }
    Ok(())
}

async fn handle_chat_action(event: ChatActionEvent) -> HandlerResult {
    let result: anyhow::Result<()> = async {
        let ctx = event.ctx();
        let bot_me = ctx.tg.get_me().await?;
        if (event.user_kicked() || event.user_left()) && event.user_id() == Some(bot_me.id) {
            let channel_id = event.chat_id();
            if let Some(existing) = channels::get_channel(&ctx.app.db, channel_id).await? {
                if channels::delete_channel(&ctx.app.db, channel_id).await {
                    bump_channel_gate_generation(ctx).await;
                }
                tracing::info!(
                    "Auto-removed lock channel {channel_id} ({}) because bot was removed from it",
                    existing.title
                );
                let text = texts::auto_removed_channel_text(channel_id, &existing.title, &existing.link);
                for admin_id in &ctx.app.config.admin_ids {
                    if let Err(err) = send_to(ctx, *admin_id, text.clone()).await {
                        tracing::error!("Could not notify admin {admin_id} about removed channel: {err}");
                    }
                }
            }
        }
        Ok(())
    }
    .await;
    if let Err(err) = result {
        tracing::error!("Error in handle_chat_action: {err}");
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .func_sync(|event: &MessageEvent| is_text("admin_menu.channel_lock", event.text()))
            .incoming()
            .from_users(admins.clone()),
        message_handler_channel_lock,
    )?;
    kenzo.on_message(
        MessageFilter::new().incoming().from_users(admins.clone()),
        message_handler_add_channel,
    )?;
    kenzo.on_message(
        MessageFilter::new().incoming().from_users(admins.clone()),
        message_handler_edit_channel,
    )?;
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .from_users(admins)
            .func(legacy_filter),
        message_handler_legacy_channel_lock,
    )?;
    kenzo.on_chat_action(ChatActionFilter::new(), handle_chat_action);
    Ok(())
}
