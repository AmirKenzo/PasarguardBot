use pgb_core::i18n::{is_text, tr};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pgb_domain::repo::broadcast as jobs;
use pgb_services::broadcast::manager;
use pgb_services::broadcast::markup::{sanitize_payload_json, serialize_reply_markup};
use pgb_services::broadcast::tg;
use serde_json::{Map, Value};

use super::callbacks::preview_format_name;
use super::keyboards;
use super::states::{self, step_in};
use super::texts::{self, PreviewInfo, mode_label, mode_plain_label, status_float, status_int};
use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter};
use crate::plugins::PluginContext;
use crate::state;

#[derive(Default)]
struct Album {
    message_ids: Vec<i32>,
    ready: bool,
    processed: bool,
}

static ALBUMS: LazyLock<Mutex<HashMap<i64, Album>>> = LazyLock::new(Default::default);

fn albums() -> MutexGuard<'static, HashMap<i64, Album>> {
    ALBUMS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn has_file_media(event: &MessageEvent) -> bool {
    match event.media() {
        None | Some(grammers_tl_types::enums::MessageMedia::Empty) => false,
        Some(media) => !tg::is_web_page(Some(media)),
    }
}

async fn show_broadcast_entry_menu(
    event: &MessageEvent,
    create_mode: &str,
    menu_title: &str,
    in_progress_label: &str,
) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    if let Some(active_job) = jobs::get_active_job(db).await {
        let status = manager().get_status(ctx, active_job.id).await;
        if let Some(status) = status
            && status.get("status").and_then(Value::as_str) == Some("running")
        {
            let mode_name = mode_label(&active_job.target_mode);
            let progress = status_float(&status, "progress_percent");
            let sent = status_int(&status, "sent_ok")
                + status_int(&status, "sent_fail")
                + status_int(&status, "blocked")
                + status_int(&status, "deleted");
            let total = status_int(&status, "total_targets");
            let queue_count = jobs::count_queued_jobs(db).await;
            let admin_mention = tr(
                "admin_broadcast.admin_mention",
                &[("created_by", &active_job.created_by)],
            );
            let info_text = texts::active_broadcast_info_text(
                &admin_mention,
                &mode_name,
                progress,
                sent,
                total,
                status_int(&status, "sent_ok"),
                status_int(&status, "sent_fail"),
                queue_count,
                in_progress_label,
            );
            event
                .respond(info_text)
                .html()
                .buttons(keyboards::active_broadcast_buttons(create_mode))
                .await?;
            return Ok(());
        }
    }

    let incomplete_count = jobs::get_incomplete_jobs(db).await.len();
    event
        .respond(texts::broadcast_menu_text(menu_title))
        .buttons(keyboards::broadcast_menu_buttons(incomplete_count, create_mode))
        .await?;
    Ok(())
}

async fn collect_album(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let Some(grouped_id) = event.grouped_id() else {
        return Ok(());
    };
    let sender_id = event.sender_id();
    if !event.bot().is_admin(sender_id) {
        return Ok(());
    }
    let step = state::get_step(event.ctx(), sender_id).await;
    if !step_in(step.as_deref(), &states::ALBUM_COLLECT_STEPS) {
        return Ok(());
    }

    {
        let mut albums = albums();
        let album = albums.entry(grouped_id).or_default();
        if album.processed {
            return Ok(());
        }
        album.message_ids.push(event.id());
    }

    tokio::time::sleep(Duration::from_secs(2)).await;

    let mut albums = albums();
    if let Some(album) = albums.get_mut(&grouped_id) {
        album.message_ids.sort_unstable();
        if !album.ready {
            album.ready = true;
            tracing::info!(
                "Album {grouped_id} collected with {} messages.",
                album.message_ids.len()
            );
        }
    }
    Ok(())
}

fn album_is_ready(grouped_id: i64) -> bool {
    albums().get(&grouped_id).is_some_and(|album| album.ready)
}

enum AlbumOutcome {
    Payload(Vec<i32>),
    NotReady,
    Skip,
}

fn take_album(grouped_id: i64, message_id: i32) -> AlbumOutcome {
    let mut albums = albums();
    let Some(album) = albums.get_mut(&grouped_id).filter(|album| album.ready) else {
        return AlbumOutcome::NotReady;
    };
    if album.processed {
        tracing::debug!("Album {grouped_id} already processed, skipping");
        return AlbumOutcome::Skip;
    }
    if album
        .message_ids
        .first()
        .is_some_and(|first| *first != message_id)
    {
        tracing::debug!("Skipping job creation for album message {message_id}, waiting for first message");
        return AlbumOutcome::Skip;
    }
    album.processed = true;
    let ids = album.message_ids.clone();
    albums.remove(&grouped_id);
    AlbumOutcome::Payload(ids)
}

fn base_payload(is_forward: bool, message_ids: Vec<i32>, from_chat: i64) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("is_forward".into(), Value::Bool(is_forward));
    payload.insert("message_ids".into(), Value::from(message_ids));
    payload.insert("from_chat".into(), Value::from(from_chat));
    payload.insert("keep_author".into(), Value::Bool(is_forward));
    payload
}

async fn handle_collected_message(
    event: &MessageEvent,
    sender_id: i64,
    is_forward: bool,
) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let msg = event.message();

    let payload = if let Some(grouped_id) = msg.grouped_id {
        let mut waited = 0.0;
        while !album_is_ready(grouped_id) {
            tokio::time::sleep(Duration::from_millis(500)).await;
            waited += 0.5;
            if waited >= 10.0 {
                tracing::warn!("Timeout waiting for album {grouped_id}");
                break;
            }
        }
        let message_ids = match take_album(grouped_id, msg.id) {
            AlbumOutcome::Payload(ids) => ids,
            AlbumOutcome::NotReady => {
                event.respond(tr("admin_broadcast.album_failed", &[])).await?;
                return Ok(());
            }
            AlbumOutcome::Skip => return Ok(()),
        };
        let count = message_ids.len();
        let payload = base_payload(is_forward, message_ids, event.chat_id());
        tracing::info!(
            "Album with {count} messages ready for {}.",
            if is_forward { "forward" } else { "send" }
        );
        payload
    } else {
        let serialized_buttons = serialize_reply_markup(msg.reply_markup.as_ref());
        let text = if event.text().is_empty() {
            event.raw_text().to_string()
        } else {
            event.text().to_string()
        };
        let mut payload = if is_forward || has_file_media(event) || text.is_empty() {
            let mut payload = base_payload(is_forward, vec![msg.id], event.chat_id());
            if !text.is_empty() {
                payload.insert("text".into(), Value::String(text));
            }
            payload
        } else {
            let mut payload = Map::new();
            payload.insert("is_forward".into(), Value::Bool(false));
            payload.insert("keep_author".into(), Value::Bool(false));
            payload.insert("text".into(), Value::String(text));
            payload
        };
        if let Some(buttons) = serialized_buttons {
            payload.insert("buttons".into(), Value::Array(buttons));
        }
        payload
    };

    let payload = sanitize_payload_json(&Value::Object(payload));

    let Some(job_id) = manager()
        .create_job(ctx, sender_id, "active", payload, 0, 10, 2000)
        .await
    else {
        event.respond(tr("admin_broadcast.create_failed", &[])).await?;
        state::set_step(ctx, sender_id, states::PANEL_STEP).await;
        return Ok(());
    };

    let target_count = manager().count_targets(ctx, job_id).await;
    if target_count == 0 {
        event.respond(tr("admin_broadcast.no_targets", &[])).await?;
        state::set_step(ctx, sender_id, states::PANEL_STEP).await;
        return Ok(());
    }

    jobs::update_job(db, job_id, vec![("status", "pending_confirm".into())]).await;

    let Some(job) = jobs::get_job(db, job_id).await else {
        event.respond(tr("admin_broadcast.fetch_failed", &[])).await?;
        state::set_step(ctx, sender_id, states::PANEL_STEP).await;
        return Ok(());
    };

    state::set_step(ctx, sender_id, states::BROADCAST_CONFIRM_STEP).await;

    let mode_name = mode_plain_label(&job.target_mode);
    let batch_delay_str = texts::format_batch_delay(job.batch_delay_ms);
    let estimated_seconds =
        texts::calculate_estimated_time(target_count, job.delay_ms, job.batch_size, job.batch_delay_ms);
    let estimated_time_str = texts::format_duration(estimated_seconds);
    let text = texts::preview_text(&PreviewInfo {
        is_forward,
        target_count,
        mode_name: &mode_name,
        delay_ms: job.delay_ms,
        batch_size: job.batch_size,
        batch_delay_str: &batch_delay_str,
        estimated_time_str: &estimated_time_str,
        format_name: preview_format_name(&job),
    });
    event
        .respond(text)
        .buttons(keyboards::confirm_buttons(job_id))
        .await?;
    Ok(())
}

async fn message_handler_send_toall(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx();
    let sender_id = event.sender_id();
    if !event.bot().is_admin(sender_id) {
        return Ok(());
    }
    let current_step = state::get_step(ctx, sender_id).await;
    let current = current_step.as_deref();
    let text = event.text();

    if is_text("admin_menu.broadcast", text) {
        if current == Some(states::SENDING_IN_PROGRESS_STEP) {
            event.respond(tr("admin_broadcast.send_in_progress", &[])).await?;
            return Ok(());
        }
        show_broadcast_entry_menu(
            &event,
            "send",
            &tr("admin_broadcast.menu_title", &[]),
            &tr("admin_broadcast.label", &[]),
        )
        .await?;
        return Ok(());
    }

    if is_text("admin_menu.forward_broadcast", text) {
        if current == Some(states::SENDING_IN_PROGRESS_STEP) {
            event
                .respond(tr("admin_broadcast.forward_in_progress", &[]))
                .await?;
            return Ok(());
        }
        show_broadcast_entry_menu(
            &event,
            "forward",
            &tr("admin_broadcast.forward_menu_title", &[]),
            &tr("admin_broadcast.forward_label", &[]),
        )
        .await?;
        return Ok(());
    }

    if is_text("common.back_to_panel", text) && step_in(current, &states::CANCEL_BACK_STEPS) {
        state::set_step(ctx, sender_id, states::PANEL_STEP).await;
        event
            .respond(tr("admin_broadcast.cancelled_to_panel", &[]))
            .await?;
        return Ok(());
    }

    if step_in(current, &states::ALBUM_COLLECT_STEPS) && !is_text("common.back_to_panel", text) {
        let is_forward = current == Some(states::FORWARD2ALL_STEP);
        handle_collected_message(&event, sender_id, is_forward).await?;
    }

    if current == Some(states::BROADCAST_SETTINGS_STEP) {
        event
            .respond(tr("admin_broadcast.use_settings_buttons", &[]))
            .await?;
    }
    Ok(())
}

async fn send_to_all_filter(event: MessageEvent) -> bool {
    let sender_id = event.sender_id();
    if !event.bot().is_admin(sender_id) {
        return false;
    }
    let step = state::get_step(event.ctx(), sender_id).await;
    step_in(step.as_deref(), &states::SEND_TO_ALL_FILTER_STEPS)
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .from_users(admins.clone())
            .func_sync(|event| event.grouped_id().is_some()),
        collect_album,
    )?;
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .from_users(admins)
            .func(send_to_all_filter),
        message_handler_send_toall,
    )?;
    Ok(())
}
