use crate::keyboards::registry::is_menu_button;
use crate::keyboards::registry::static_text;
use pgb_core::i18n::tr;
use std::future::Future;
use std::time::Duration;

use pgb_domain::texts::{default_bot_text, get_bot_text};
use pgb_services::Ctx;
use pgb_telegram::ParseMode;

use crate::framework::{
    CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation,
};
use crate::keyboards::common::is_keyboard_config_step;
use crate::keyboards::help::get_help_buttons;
use crate::keyboards::home::home_back_button;
use crate::keyboards::markup::InlineButton;
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::PluginContext;
use crate::plugins::user::{offline_callback, user_lang};
use crate::shared::messages::message_drafts::send_message_draft;
use crate::shared::utils::help_download::{
    APP_LIST_ERROR, APP_NOT_FOUND, AppListView, BACK_TO_HELP_DATA, CUSTOM_MESSAGE_ERROR,
    DOWNLOAD_UNAVAILABLE, DownloadEvent, app_list_view, download_all_app_files, download_app_file,
    download_app_files_by_category, download_app_files_by_target, ios_app_url, processing_callbacks,
};
use crate::shared::utils::rate_limit::{DEFAULT_DEBOUNCE_SECONDS, debounce_callback};
use crate::state::get_step;

pub const MODULE_NAME: &str = "user.help";
pub const MODULE_DESCRIPTION: &str = "User help menu and app download callbacks";

const DOWNLOAD_PREFIX: &str = "Download_";

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_message(
        MessageFilter::new().incoming().func(help_menu_filter),
        bot_is_offline(help_menu_handler),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data(BACK_TO_HELP_DATA),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, offline_callback(callback_back_to_help)),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern(r"^Download_"),
        bot_is_offline(help_download_user_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern(r"^IOS_"),
        bot_is_offline(help_download_ios_callback),
    )?;
    Ok(())
}

async fn help_text(ctx: &Ctx, lang: &str) -> String {
    let default = default_bot_text(&ctx.app.i18n, "help_message", None).unwrap_or_default();
    get_bot_text(&ctx.app.db, "help_message", &default, Some(lang)).await
}

pub async fn callback_back_to_help(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let lang = user_lang(&ctx, user_id).await;
    let text = help_text(&ctx, lang).await;
    let mut rows = get_help_buttons(&ctx, Some(user_id)).await;
    rows.push(vec![home_back_button()]);
    match event.edit(text).buttons(rows).send().await {
        Ok(()) => {}
        Err(err) if err.rpc_name() == Some("MESSAGE_NOT_MODIFIED") => {
            event.answer().send().await?;
        }
        Err(err) => {
            tracing::error!("Error in callback_back_to_help: {err}");
            event.answer_alert(static_text("help.back_failed")).send().await?;
        }
    }
    stop_propagation()
}

async fn download_once(
    event: &CallbackEvent,
    data: &str,
    download: impl Future<Output = anyhow::Result<()>>,
) -> anyhow::Result<bool> {
    let key = format!("{}:{data}", event.sender_id());
    let inserted = processing_callbacks()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key.clone());
    if !inserted {
        event
            .answer()
            .message(static_text("help.processing"))
            .send()
            .await?;
        return Ok(false);
    }
    let result = download.await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    processing_callbacks()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&key);
    result?;
    Ok(true)
}

async fn send_app_list(event: &CallbackEvent, ctx: &Ctx, app_key: &str) -> anyhow::Result<()> {
    match app_list_view(ctx, app_key).await? {
        AppListView::CustomMessage { text, buttons } => {
            if event.edit(text).buttons(buttons).send().await.is_err() {
                event
                    .answer_alert(static_text(CUSTOM_MESSAGE_ERROR))
                    .send()
                    .await?;
            }
        }
        AppListView::List { text, buttons } => {
            if event.edit(text).buttons(buttons).send().await.is_err() {
                event.answer_alert(static_text(APP_LIST_ERROR)).send().await?;
            }
        }
        AppListView::NotFound => {
            event.answer_alert(static_text(APP_NOT_FOUND)).send().await?;
        }
        AppListView::Unavailable => {
            event
                .answer_alert(static_text(DOWNLOAD_UNAVAILABLE))
                .send()
                .await?;
        }
        AppListView::Failed => {
            event.answer_alert(static_text(APP_LIST_ERROR)).send().await?;
        }
    }
    Ok(())
}

async fn help_download_user_callback(event: CallbackEvent) -> HandlerResult {
    let data = event.data_str();
    let rest = data.strip_prefix(DOWNLOAD_PREFIX).unwrap_or(&data).to_string();
    let ctx = event.ctx().clone();
    let download = DownloadEvent {
        chat_id: event.chat_id(),
        sender_id: event.sender_id(),
        message_id: event.message_id(),
        callback_query_id: Some(event.query_id()),
    };

    let outcome = if let Some(app_key) = rest.strip_suffix("_all") {
        download_once(&event, &data, download_all_app_files(&ctx, &download, app_key)).await
    } else if let Some((app_key, target_id)) = rest.split_once("_t_") {
        download_once(
            &event,
            &data,
            download_app_files_by_target(&ctx, &download, app_key, target_id),
        )
        .await
    } else if let Some((app_key, index)) = rest.rsplit_once("_os_") {
        match index.parse::<i64>() {
            Ok(category) => {
                download_once(
                    &event,
                    &data,
                    download_app_files_by_category(&ctx, &download, app_key, category),
                )
                .await
            }
            Err(_) => event
                .answer_alert(static_text("help.invalid_request"))
                .send()
                .await
                .map(|_| true)
                .map_err(Into::into),
        }
    } else if let Some(app_key) = rest.strip_suffix("_2") {
        download_once(&event, &data, download_app_file(&ctx, &download, app_key)).await
    } else {
        send_app_list(&event, &ctx, &rest).await.map(|()| true)
    };

    match outcome {
        Ok(true) => stop_propagation(),
        Ok(false) => Ok(()),
        Err(err) => {
            tracing::error!("help_download user callback: {err}");
            event.answer_alert(static_text("help.error")).send().await?;
            stop_propagation()
        }
    }
}

async fn help_download_ios_callback(event: CallbackEvent) -> HandlerResult {
    let data = event.data_str();
    let app_key = data.split_once('_').map_or("", |(_, key)| key);
    match ios_app_url(app_key) {
        None => {
            event.answer_alert(static_text("help.ios_missing")).send().await?;
        }
        Some(url) => {
            let text = tr("help.ios_store", &[("url", &url)]);
            let buttons = vec![vec![InlineButton::inline(
                static_text("common.back_plain"),
                BACK_TO_HELP_DATA,
            )]];
            match event.edit(text).buttons(buttons).send().await {
                Ok(()) => {}
                Err(err) if err.rpc_name() == Some("MESSAGE_NOT_MODIFIED") => {
                    event.answer().send().await?;
                }
                Err(err) => {
                    tracing::error!("help_download ios callback: {err}");
                    event.answer_alert(static_text("help.ios_failed")).send().await?;
                }
            }
        }
    }
    stop_propagation()
}

async fn help_menu_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    let ctx = event.ctx();
    let step = get_step(ctx, event.sender_id()).await;
    if step.as_deref() == Some("ban") || is_keyboard_config_step(step.as_deref()) {
        return false;
    }
    let msg = event.text();
    if msg == "/help" {
        return true;
    }
    is_menu_button(&ctx.app.db, "bt.menu_help", msg).await
}

async fn help_menu_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let lang = user_lang(&ctx, user_id).await;
    let text = help_text(&ctx, lang).await;
    send_message_draft(
        &ctx.tg,
        event.chat_id(),
        &text,
        Some(ParseMode::CustomMarkdown),
        Duration::from_millis(100),
        3,
    )
    .await;
    event
        .respond(text)
        .buttons(get_help_buttons(&ctx, Some(user_id)).await)
        .await?;
    stop_propagation()
}
