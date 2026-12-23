use pgb_core::i18n::tr;
use pgb_domain::models::Channel;
use pgb_domain::repo::channels;

use super::{keyboards, states, texts};
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult};
use crate::plugins::PluginContext;
use crate::plugins::admin::admin_home::edit_to_admin_home;
use crate::shared::guards::channel_gate::bump_channel_gate_generation;
use crate::shared::utils::channels::LockChannel;
use crate::state;

pub fn lock_channel(channel: Channel) -> LockChannel {
    LockChannel {
        id: channel.id,
        title: channel.title,
        link: channel.link,
    }
}

fn channel_id_from(event: &CallbackEvent) -> anyhow::Result<i64> {
    let data = event.data_str();
    let raw = data
        .split(':')
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("list index out of range"))?;
    Ok(raw.parse()?)
}

async fn callback_lock_channels_back(event: CallbackEvent) -> HandlerResult {
    tracing::info!("callback_lock_channels_back");
    edit_to_admin_home(&event).await
}

async fn show_channel_list(event: &CallbackEvent) -> HandlerResult {
    let channels = channels::get_all_channels(&event.ctx().app.db).await?;
    if channels.is_empty() {
        event
            .edit(tr("admin_channel_lock.list_empty", &[]))
            .buttons(keyboards::back_to_menu_button())
            .await?;
        return Ok(());
    }
    event
        .edit(texts::list_text(channels.len()))
        .buttons(keyboards::channel_list_buttons(&channels))
        .await?;
    Ok(())
}

async fn callback_lock_channels_list(event: CallbackEvent) -> HandlerResult {
    tracing::info!("callback_lock_channels_list");
    show_channel_list(&event).await
}

async fn callback_lock_channels_back_to_menu(event: CallbackEvent) -> HandlerResult {
    tracing::info!("callback_lock_channels_back_to_menu");
    let ctx = event.ctx();
    state::set_step(ctx, event.sender_id(), states::PANEL_STEP).await;
    let channels = channels::get_all_channels(&ctx.app.db).await?;
    event
        .edit(texts::main_menu_text(channels.len()))
        .buttons(keyboards::main_menu_buttons())
        .await?;
    Ok(())
}

async fn callback_lock_channels_back_to_list(event: CallbackEvent) -> HandlerResult {
    tracing::info!("callback_lock_channels_back_to_list");
    show_channel_list(&event).await
}

async fn callback_lock_channels_view(event: CallbackEvent) -> HandlerResult {
    tracing::info!("callback_lock_channels_view");
    let channel_id = channel_id_from(&event)?;
    let Some(channel) = channels::get_channel(&event.ctx().app.db, channel_id).await? else {
        event
            .answer_alert(tr("admin_channel_lock.not_found_alert", &[]))
            .send()
            .await?;
        return Ok(());
    };
    let info = lock_channel(channel);
    event
        .edit(texts::channel_detail_text(&info))
        .buttons(keyboards::channel_detail_buttons(&info))
        .await?;
    Ok(())
}

async fn callback_lock_channels_edit_link(event: CallbackEvent) -> HandlerResult {
    tracing::info!("callback_lock_channels_edit_link");
    let ctx = event.ctx();
    let channel_id = channel_id_from(&event)?;
    state::set_step(ctx, event.sender_id(), states::LOCK_EDIT_LINK_STEP).await;
    state::set_data(
        ctx,
        event.sender_id(),
        states::LOCK_EDIT_CHANNEL_ID_KEY,
        channel_id,
    )
    .await;
    event
        .edit(tr("admin_channel_lock.link_prompt", &[]))
        .buttons(keyboards::edit_link_back_button(channel_id))
        .await?;
    Ok(())
}

async fn callback_lock_channels_edit_title(event: CallbackEvent) -> HandlerResult {
    tracing::info!("callback_lock_channels_edit_title");
    let ctx = event.ctx();
    let channel_id = channel_id_from(&event)?;
    state::set_step(ctx, event.sender_id(), states::LOCK_EDIT_TITLE_STEP).await;
    state::set_data(
        ctx,
        event.sender_id(),
        states::LOCK_EDIT_CHANNEL_ID_KEY,
        channel_id,
    )
    .await;
    event
        .edit(tr("admin_channel_lock.title_prompt", &[]))
        .buttons(keyboards::edit_title_back_button(channel_id))
        .await?;
    Ok(())
}

async fn callback_lock_channels_delete(event: CallbackEvent) -> HandlerResult {
    tracing::info!("callback_lock_channels_delete");
    let channel_id = channel_id_from(&event)?;
    let Some(channel) = channels::get_channel(&event.ctx().app.db, channel_id).await? else {
        event
            .answer_alert(tr("admin_channel_lock.not_found_alert", &[]))
            .send()
            .await?;
        return Ok(());
    };
    event
        .edit(texts::delete_confirm_text(&lock_channel(channel)))
        .buttons(keyboards::delete_confirm_buttons(channel_id))
        .await?;
    Ok(())
}

async fn callback_lock_channels_confirm_delete(event: CallbackEvent) -> HandlerResult {
    tracing::info!("callback_lock_channels_confirm_delete");
    let db = &event.ctx().app.db;
    let channel_id = channel_id_from(&event)?;
    if channels::get_channel(db, channel_id).await?.is_none() {
        event
            .answer_alert(tr("admin_channel_lock.not_found_alert", &[]))
            .send()
            .await?;
        return Ok(());
    }
    if channels::delete_channel(db, channel_id).await {
        bump_channel_gate_generation(event.ctx()).await;
    }
    event
        .answer_text(tr("admin_channel_lock.deleted", &[]))
        .send()
        .await?;
    show_channel_list(&event).await
}

async fn callback_lock_channels_add(event: CallbackEvent) -> HandlerResult {
    tracing::info!("callback_lock_channels_add");
    state::set_step(event.ctx(), event.sender_id(), states::LOCK_ADD_CHANNEL_STEP).await;
    event
        .edit(tr("admin_channel_lock.add_instructions", &[]))
        .buttons(keyboards::add_channel_back_button())
        .await?;
    Ok(())
}

fn exact(admins: &[i64], data: &'static str) -> CallbackFilter {
    let admins = admins.to_vec();
    CallbackFilter::new().func_sync(move |event: &CallbackEvent| {
        admins.contains(&event.sender_id()) && event.data() == data.as_bytes()
    })
}

fn prefix(admins: &[i64], prefix: &'static str) -> CallbackFilter {
    let admins = admins.to_vec();
    CallbackFilter::new().func_sync(move |event: &CallbackEvent| {
        admins.contains(&event.sender_id()) && event.data().starts_with(prefix.as_bytes())
    })
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_callback(
        exact(&admins, states::LOCK_CHANNELS_BACK),
        callback_lock_channels_back,
    )?;
    kenzo.on_callback(
        exact(&admins, states::LOCK_CHANNELS_LIST),
        callback_lock_channels_list,
    )?;
    kenzo.on_callback(
        exact(&admins, states::LOCK_CHANNELS_BACK_TO_MENU),
        callback_lock_channels_back_to_menu,
    )?;
    kenzo.on_callback(
        exact(&admins, states::LOCK_CHANNELS_BACK_TO_LIST),
        callback_lock_channels_back_to_list,
    )?;
    kenzo.on_callback(
        prefix(&admins, states::LOCK_CHANNELS_VIEW_PREFIX),
        callback_lock_channels_view,
    )?;
    kenzo.on_callback(
        prefix(&admins, states::LOCK_CHANNELS_EDIT_LINK_PREFIX),
        callback_lock_channels_edit_link,
    )?;
    kenzo.on_callback(
        prefix(&admins, states::LOCK_CHANNELS_EDIT_TITLE_PREFIX),
        callback_lock_channels_edit_title,
    )?;
    kenzo.on_callback(
        prefix(&admins, states::LOCK_CHANNELS_DELETE_PREFIX),
        callback_lock_channels_delete,
    )?;
    kenzo.on_callback(
        prefix(&admins, states::LOCK_CHANNELS_CONFIRM_DELETE_PREFIX),
        callback_lock_channels_confirm_delete,
    )?;
    kenzo.on_callback(
        exact(&admins, states::LOCK_CHANNELS_ADD),
        callback_lock_channels_add,
    )?;
    Ok(())
}
