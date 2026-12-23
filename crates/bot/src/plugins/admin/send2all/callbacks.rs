use pgb_core::i18n::tr;
use std::collections::HashSet;
use std::time::Duration;

use pgb_domain::db::SqlValue;
use pgb_domain::models::BroadcastJob;
use pgb_domain::pyfmt::{fmt_fixed, fmt_int_commas};
use pgb_domain::repo::broadcast as jobs;
use pgb_services::Ctx;
use pgb_services::broadcast::manager;
use pgb_services::broadcast::markup::deserialize_buttons;
use pgb_services::broadcast::payload_format::{format_label, is_text_only_payload, set_message_type};
use pgb_services::broadcast::rich::send_rich_message;
use pgb_services::broadcast::tg;
use pgb_telegram::{ParseMode, TextMessage, TgError};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use super::keyboards;
use super::states;
use super::texts::{
    self, PreviewInfo, TARGET_MODES, mode_label, mode_settings_label, status_float, status_label,
};
use crate::framework::{CallbackEvent, CallbackFilter, EditBuilder, EditTarget, EventCommon, HandlerResult};
use crate::keyboards::admin::panel_back;
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::plugins::PluginContext;
use crate::state;

const BROADCAST_MONITOR_POLL_SECONDS: u64 = 5;

#[derive(Debug, Clone, Copy)]
pub struct MonitorMessage {
    pub chat_id: i64,
    pub id: i32,
}

impl MonitorMessage {
    fn edit(&self, ctx: &Ctx, text: impl Into<String>) -> EditBuilder {
        EditBuilder::new(
            ctx.tg.clone(),
            EditTarget {
                chat_id: self.chat_id,
                message_id: self.id,
            },
            Some(text.into()),
        )
    }
}

fn not_modified(err: &TgError) -> bool {
    err.rpc_name() == Some("MESSAGE_NOT_MODIFIED")
}

fn json_int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| number.as_f64().map(|f| f as i64)),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn truthy(value: Option<&Value>) -> bool {
    pgb_domain::db::json_truthy(value.unwrap_or(&Value::Null))
}

async fn persist_monitor_message_id(ctx: &Ctx, job_id: i64, msg_id: i32) {
    let db = &ctx.app.db;
    let Some(job) = jobs::get_job(db, job_id).await else {
        return;
    };
    let mut payload = job.payload_json.as_object().cloned().unwrap_or_default();
    if payload.get("_monitor_msg_id").and_then(json_int) == Some(i64::from(msg_id)) {
        return;
    }
    payload.insert("_monitor_msg_id".into(), json!(msg_id));
    jobs::update_job(
        db,
        job_id,
        vec![("payload_json", SqlValue::json(&Value::Object(payload)))],
    )
    .await;
}

fn start_monitor_task(ctx: &Ctx, message: MonitorMessage, job_id: i64, admin_id: i64) -> JoinHandle<()> {
    let ctx = ctx.clone();
    tokio::spawn(async move { monitor_broadcast_status(&ctx, message, job_id, admin_id).await })
}

pub async fn resume_broadcast_monitors(ctx: &Ctx) {
    let db = &ctx.app.db;
    let mut list: Vec<BroadcastJob> = Vec::new();
    let mut seen_ids: HashSet<i64> = HashSet::new();

    if let Some(active_job) = jobs::get_active_job(db).await {
        seen_ids.insert(active_job.id);
        list.push(active_job);
    }
    if let Some(paused_job) = jobs::get_paused_job(db).await
        && seen_ids.insert(paused_job.id)
    {
        list.push(paused_job);
    }
    for queued_job in jobs::get_queued_jobs(db).await {
        if seen_ids.insert(queued_job.id) {
            list.push(queued_job);
        }
    }

    for job in list {
        let admin_id = job.created_by;
        let mut message = None;
        let monitor_msg_id = job
            .payload_json
            .get("_monitor_msg_id")
            .filter(|value| truthy(Some(value)))
            .and_then(json_int)
            .and_then(|id| i32::try_from(id).ok());
        if let Some(monitor_msg_id) = monitor_msg_id {
            match ctx.tg.get_messages(admin_id, &[monitor_msg_id]).await {
                Ok(fetched) => {
                    if fetched.into_iter().next().flatten().is_some() {
                        message = Some(MonitorMessage {
                            chat_id: admin_id,
                            id: monitor_msg_id,
                        });
                    }
                }
                Err(err) => tracing::warn!("Could not load stored monitor message for job {}: {err}", job.id),
            }
        }

        let message = match message {
            Some(message) => {
                if let Err(err) = message.edit(ctx, texts::resumed_monitor_header(&job)).await {
                    tracing::warn!("Could not edit stored monitor message for job {}: {err}", job.id);
                }
                message
            }
            None => {
                let text = TextMessage::new(texts::resumed_monitor_header(&job), ParseMode::CustomMarkdown);
                match ctx.tg.send_message(admin_id, &text).await {
                    Ok(Some(id)) => {
                        persist_monitor_message_id(ctx, job.id, id).await;
                        MonitorMessage {
                            chat_id: admin_id,
                            id,
                        }
                    }
                    Ok(None) => {
                        tracing::error!(
                            "Could not resume broadcast monitor for job {}: no message id",
                            job.id
                        );
                        continue;
                    }
                    Err(err) => {
                        tracing::error!("Could not resume broadcast monitor for job {}: {err}", job.id);
                        continue;
                    }
                }
            }
        };

        start_monitor_task(ctx, message, job.id, admin_id);
        tracing::info!("Resumed broadcast monitor for job {} (admin={admin_id})", job.id);
    }
}

async fn edit_settings_view(event: &CallbackEvent, job_id: i64) -> anyhow::Result<()> {
    let Some(job) = jobs::get_job(&event.ctx().app.db, job_id).await else {
        event
            .answer_alert(tr("admin_broadcast.job_not_found", &[]))
            .await?;
        return Ok(());
    };
    event
        .edit(texts::settings_text(&job))
        .buttons(keyboards::settings_buttons(job_id, &job))
        .await?;
    Ok(())
}

pub fn preview_format_name(job: &BroadcastJob) -> Option<&'static str> {
    let payload = &job.payload_json;
    if is_text_only_payload(payload) || truthy(payload.get("parse_mode")) {
        return Some(format_label(payload.get("parse_mode").and_then(Value::as_str)));
    }
    None
}

async fn edit_preview_view(event: &CallbackEvent, job: &BroadcastJob) -> anyhow::Result<()> {
    let count = job.total_targets;
    let is_forward = truthy(job.payload_json.get("is_forward"));
    let estimated_seconds =
        texts::calculate_estimated_time(count, job.delay_ms, job.batch_size, job.batch_delay_ms);
    let mode_name = mode_settings_label(&job.target_mode);
    let batch_delay_str = texts::format_batch_delay(job.batch_delay_ms);
    let estimated_time_str = texts::format_duration(estimated_seconds);
    let text = texts::preview_text(&PreviewInfo {
        is_forward,
        target_count: count,
        mode_name: &mode_name,
        delay_ms: job.delay_ms,
        batch_size: job.batch_size,
        batch_delay_str: &batch_delay_str,
        estimated_time_str: &estimated_time_str,
        format_name: preview_format_name(job),
    });
    event
        .edit(text)
        .buttons(keyboards::confirm_buttons(job.id))
        .await?;
    Ok(())
}

async fn edit_job_detail_view(event: &CallbackEvent, job: &BroadcastJob) -> anyhow::Result<()> {
    event
        .edit(texts::job_detail_text(job))
        .buttons(keyboards::job_detail_buttons(job.id, &job.status))
        .await?;
    Ok(())
}

async fn safe_answer(event: &CallbackEvent, message: &str, alert: bool) {
    if let Err(err) = event.answer_text(message).alert(alert).await
        && err.rpc_name() != Some("QUERY_ID_INVALID")
    {
        tracing::debug!("Error answering callback: {err}");
    }
}

fn part(data: &str, index: usize) -> anyhow::Result<&str> {
    data.split(':')
        .nth(index)
        .ok_or_else(|| anyhow::anyhow!("list index out of range"))
}

fn int_part(data: &str, index: usize) -> anyhow::Result<i64> {
    let raw = part(data, index)?;
    raw.trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid literal for int() with base 10: {raw:?}"))
}

async fn job_or_alert(
    event: &CallbackEvent,
    job_id: i64,
    text: &str,
) -> anyhow::Result<Option<BroadcastJob>> {
    let job = jobs::get_job(&event.ctx().app.db, job_id).await;
    if job.is_none() {
        event.answer_alert(text).await?;
    }
    Ok(job)
}

async fn callback_handler(event: CallbackEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let sender_id = event.sender_id();
    if !event.bot().is_admin(sender_id) {
        return Ok(());
    }
    let data = event.data_str();
    if let Err(err) = dispatch(&event, sender_id, &data).await {
        tracing::error!("Error handling broadcast callback: {err:?}");
        event
            .answer_alert(tr("admin_broadcast.request_failed", &[]))
            .await?;
    }
    Ok(())
}

async fn confirm(event: &CallbackEvent, sender_id: i64, job_id: i64) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let job = jobs::get_job(db, job_id).await;
    let message = MonitorMessage {
        chat_id: event.chat_id(),
        id: event.message_id(),
    };

    if let Some(active_job) = jobs::get_active_job(db)
        .await
        .filter(|active| active.id != job_id)
    {
        event.answer().await?;
        jobs::update_job(db, job_id, vec![("status", "queued".into())]).await;
        let queue_position = jobs::get_queue_position(db, job_id).await;
        let active_status = manager().get_status(ctx, active_job.id).await;
        let active_mode = mode_label(&active_job.target_mode);
        let active_progress = active_status
            .map(|status| status_float(&status, "progress_percent"))
            .unwrap_or(0.0);
        let job = job.ok_or_else(|| anyhow::anyhow!("'NoneType' object has no attribute 'target_mode'"))?;
        let job_mode = mode_label(&job.target_mode);
        let queue_text = texts::queue_status_text(
            job_id,
            &job_mode,
            job.total_targets,
            queue_position,
            Some((&active_mode, active_progress)),
        );
        event.edit(queue_text).await?;
        state::set_step(ctx, sender_id, states::PANEL_STEP).await;
        start_monitor_task(ctx, message, job_id, sender_id);
        return Ok(());
    }

    event.answer().await?;
    message.edit(ctx, tr("admin_broadcast.starting", &[])).await?;
    let monitor_task = start_monitor_task(ctx, message, job_id, sender_id);
    let (success, start_message) = manager().confirm_start(ctx, job_id).await;
    if success {
        state::set_step(ctx, sender_id, states::PANEL_STEP).await;
    } else {
        if message.edit(ctx, format!("❌ {start_message}")).await.is_err() {
            event.answer_alert(start_message).await?;
        }
        monitor_task.abort();
    }
    Ok(())
}

async fn pause_or_resume(event: &CallbackEvent, data: &str, pause: bool) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let job_id = int_part(data, 1)?;
    let (success, message) = if pause {
        manager().pause_job(ctx, job_id).await
    } else {
        manager().resume_job(ctx, job_id).await
    };
    safe_answer(event, &message, !success).await;
    if success {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let job = jobs::get_job(&ctx.app.db, job_id).await;
        if job.is_some() && !data.contains("broadcast_job_detail") {
            return Ok(());
        }
        if let Some(job) = job {
            edit_job_detail_view(event, &job).await?;
        }
    }
    Ok(())
}

async fn selection_menu(
    event: &CallbackEvent,
    data: &str,
    text: &str,
    build: fn(i64, &BroadcastJob) -> InlineRows,
) -> anyhow::Result<()> {
    let job_id = int_part(data, 1)?;
    let Some(job) = job_or_alert(event, job_id, &tr("admin_broadcast.job_not_found", &[])).await? else {
        return Ok(());
    };
    event.edit(text).buttons(build(job_id, &job)).await?;
    Ok(())
}

async fn incomplete_list(event: &CallbackEvent) -> anyhow::Result<()> {
    let incomplete_jobs = jobs::get_incomplete_jobs(&event.ctx().app.db).await;
    if incomplete_jobs.is_empty() {
        event
            .answer_alert(tr("admin_broadcast.no_incomplete", &[]))
            .await?;
        return Ok(());
    }
    let list_text = tr("admin_broadcast.incomplete_title", &[]);
    let mut buttons: InlineRows = Vec::new();
    for job in &incomplete_jobs {
        let mode_name = mode_label(&job.target_mode);
        let status_name = status_label(&job.status);
        let sent = texts::job_sent(job);
        let total = job.total_targets;
        let progress = if total > 0 {
            sent as f64 / total as f64 * 100.0
        } else {
            0.0
        };
        let job_text = format!(
            "🆔 {} | {status_name} | {mode_name} | {}%",
            job.id,
            fmt_fixed(progress, 1)
        );
        buttons.push(vec![InlineButton::inline(
            job_text,
            format!("broadcast_job_detail:{}", job.id),
        )]);
    }
    buttons.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        "broadcast_menu_back",
    )]);
    event.edit(list_text).buttons(buttons).await?;
    Ok(())
}

fn message_ids(payload: &Value) -> Vec<i32> {
    payload
        .get("message_ids")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(json_int)
                .filter_map(|id| i32::try_from(id).ok())
                .collect()
        })
        .unwrap_or_default()
}

async fn send_job_message(ctx: &Ctx, job: &BroadcastJob, sender_id: i64) -> anyhow::Result<bool> {
    let payload = &job.payload_json;
    let is_forward = truthy(payload.get("is_forward"));
    let ids = message_ids(payload);
    let from_chat = payload
        .get("from_chat")
        .filter(|value| truthy(Some(value)))
        .and_then(json_int);
    if !ids.is_empty()
        && let Some(from_chat) = from_chat
    {
        if is_forward {
            tg::forward(&ctx.tg, sender_id, from_chat, &ids, false).await?;
        } else {
            manager()
                .sender()
                .copy_message_with_buttons(ctx, job, sender_id, from_chat, &ids)
                .await?;
        }
        return Ok(true);
    }
    if truthy(payload.get("text")) {
        let text = match payload.get("text") {
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        };
        let buttons = deserialize_buttons(payload.get("buttons"));
        if payload.get("parse_mode").and_then(Value::as_str) == Some("rich") {
            send_rich_message(&ctx.tg, sender_id, &text, buttons.as_ref(), true, true)
                .await
                .map_err(|err| anyhow::anyhow!("{err}"))?;
        } else {
            let mut message = TextMessage::new(text, ParseMode::CustomMarkdown);
            message.buttons = buttons;
            ctx.tg.send_message(sender_id, &message).await?;
        }
        return Ok(true);
    }
    Ok(false)
}

async fn dispatch(event: &CallbackEvent, sender_id: i64, data: &str) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let db = &ctx.app.db;

    if data.starts_with("broadcast_confirm:") {
        let job_id = int_part(data, 1)?;
        confirm(event, sender_id, job_id).await?;
    } else if data.starts_with("broadcast_test:") {
        let job_id = int_part(data, 1)?;
        let (success, message) = manager().send_test(ctx, job_id, sender_id).await;
        event.answer_text(message).alert(!success).await?;
    } else if data.starts_with("broadcast_settings:") {
        let job_id = int_part(data, 1)?;
        edit_settings_view(event, job_id).await?;
        state::set_step(ctx, sender_id, states::BROADCAST_SETTINGS_STEP).await;
    } else if data.starts_with("broadcast_cancel:") {
        let job_id = int_part(data, 1)?;
        let (success, message) = manager().cancel_job(ctx, job_id).await;
        if success {
            event.edit(tr("admin_broadcast.cancelled", &[])).await?;
            state::set_step(ctx, sender_id, states::PANEL_STEP).await;
        } else {
            event.answer_alert(message).await?;
        }
    } else if data.starts_with("broadcast_pause:") {
        pause_or_resume(event, data, true).await?;
    } else if data.starts_with("broadcast_resume:") {
        pause_or_resume(event, data, false).await?;
    } else if data.starts_with("broadcast_back:") {
        let job_id = int_part(data, 1)?;
        let Some(job) = job_or_alert(event, job_id, &tr("admin_broadcast.job_not_found", &[])).await? else {
            return Ok(());
        };
        edit_preview_view(event, &job).await?;
        state::set_step(ctx, sender_id, states::BROADCAST_CONFIRM_STEP).await;
    } else if data.starts_with("broadcast_set_delay:") {
        selection_menu(
            event,
            data,
            &tr("admin_broadcast.choose_delay", &[]),
            keyboards::delay_selection_buttons,
        )
        .await?;
    } else if data.starts_with("broadcast_set_batch:") {
        selection_menu(
            event,
            data,
            &tr("admin_broadcast.choose_batch", &[]),
            keyboards::batch_selection_buttons,
        )
        .await?;
    } else if data.starts_with("broadcast_set_mode:") {
        selection_menu(
            event,
            data,
            &tr("admin_broadcast.choose_mode", &[]),
            keyboards::mode_selection_buttons,
        )
        .await?;
    } else if data.starts_with("broadcast_set_format:") {
        let job_id = int_part(data, 1)?;
        let Some(job) = job_or_alert(event, job_id, &tr("admin_broadcast.job_not_found", &[])).await? else {
            return Ok(());
        };
        event
            .edit(tr("admin_broadcast.choose_format", &[]))
            .buttons(keyboards::format_selection_buttons(job_id, &job))
            .await?;
    } else if data.starts_with("broadcast_set_batch_delay:") {
        selection_menu(
            event,
            data,
            &tr("admin_broadcast.choose_batch_delay", &[]),
            keyboards::batch_delay_selection_buttons,
        )
        .await?;
    } else if data.starts_with("broadcast_apply_delay:") {
        let job_id = int_part(data, 1)?;
        let new_delay = int_part(data, 2)?;
        jobs::update_job(db, job_id, vec![("delay_ms", new_delay.into())]).await;
        event
            .answer_text(tr("admin_broadcast.delay_changed", &[("delay", &new_delay)]))
            .alert(false)
            .await?;
        edit_settings_view(event, job_id).await?;
    } else if data.starts_with("broadcast_apply_batch:") {
        let job_id = int_part(data, 1)?;
        let new_batch = int_part(data, 2)?;
        jobs::update_job(db, job_id, vec![("batch_size", new_batch.into())]).await;
        event
            .answer_text(tr("admin_broadcast.batch_changed", &[("size", &new_batch)]))
            .alert(false)
            .await?;
        edit_settings_view(event, job_id).await?;
    } else if data.starts_with("broadcast_apply_batch_delay:") {
        let job_id = int_part(data, 1)?;
        let new_batch_delay = int_part(data, 2)?;
        jobs::update_job(db, job_id, vec![("batch_delay_ms", new_batch_delay.into())]).await;
        let batch_delay_str = texts::format_batch_delay(new_batch_delay);
        event
            .answer_text(tr(
                "admin_broadcast.batch_delay_changed",
                &[("delay", &batch_delay_str)],
            ))
            .alert(false)
            .await?;
        edit_settings_view(event, job_id).await?;
    } else if data.starts_with("broadcast_apply_format:") {
        let job_id = int_part(data, 1)?;
        let new_format = part(data, 2)?;
        let Some(job) = job_or_alert(event, job_id, &tr("admin_broadcast.job_not_found", &[])).await? else {
            return Ok(());
        };
        let (payload, error) = set_message_type(&job.payload_json, new_format);
        if let Some(error) = error {
            event.answer_alert(error).await?;
            return Ok(());
        }
        jobs::update_job(db, job_id, vec![("payload_json", SqlValue::json(&payload))]).await;
        event
            .answer_text(tr(
                "admin_broadcast.format_changed",
                &[(
                    "type",
                    &format_label(payload.get("parse_mode").and_then(Value::as_str)),
                )],
            ))
            .alert(false)
            .await?;
        edit_settings_view(event, job_id).await?;
    } else if data.starts_with("broadcast_apply_mode:") {
        let job_id = int_part(data, 1)?;
        let new_mode = part(data, 2)?;
        jobs::update_job(db, job_id, vec![("target_mode", new_mode.into())]).await;
        manager().count_targets(ctx, job_id).await;
        if !TARGET_MODES.contains(&new_mode) {
            anyhow::bail!("unknown broadcast mode: {new_mode:?}");
        }
        let mode_name = mode_settings_label(new_mode);
        event
            .answer_text(tr("admin_broadcast.mode_changed", &[("mode", &mode_name)]))
            .alert(false)
            .await?;
        edit_settings_view(event, job_id).await?;
    } else if data.starts_with("broadcast_create_new:") {
        let mode = part(data, 1)?;
        let step = if mode == "send" {
            states::SEND2ALL_STEP
        } else {
            states::FORWARD2ALL_STEP
        };
        state::set_step(ctx, sender_id, step).await;
        event
            .edit(texts::create_new_prompt_text())
            .buttons(panel_back())
            .parse_mode(ParseMode::Markdown)
            .await?;
    } else if data == "broadcast_incomplete_list" {
        incomplete_list(event).await?;
    } else if data.starts_with("broadcast_job_detail:") {
        let job_id = int_part(data, 1)?;
        let Some(job) = job_or_alert(event, job_id, &tr("admin_broadcast.not_found", &[])).await? else {
            return Ok(());
        };
        edit_job_detail_view(event, &job).await?;
    } else if data.starts_with("broadcast_job_get_msg:") {
        let job_id = int_part(data, 1)?;
        let Some(job) = job_or_alert(event, job_id, &tr("admin_broadcast.not_found", &[])).await? else {
            return Ok(());
        };
        event
            .answer_text(tr("admin_broadcast.sending_message", &[]))
            .alert(false)
            .await?;
        match send_job_message(ctx, &job, sender_id).await {
            Ok(true) => {}
            Ok(false) => {
                event
                    .answer_alert(tr("admin_broadcast.message_not_found", &[]))
                    .await?;
            }
            Err(err) => {
                tracing::error!("Error sending broadcast message to admin: {err}");
                event
                    .answer_alert(tr("admin_broadcast.message_failed", &[]))
                    .await?;
            }
        }
    } else if data.starts_with("broadcast_job_resend:") {
        let job_id = int_part(data, 1)?;
        let Some(job) = jobs::get_job(db, job_id).await else {
            safe_answer(event, &tr("admin_broadcast.not_found", &[]), true).await;
            return Ok(());
        };
        jobs::update_job(db, job_id, vec![("status", "pending_confirm".into())]).await;
        let sent = texts::job_sent(&job);
        let remaining = job.total_targets - sent;
        safe_answer(event, &tr("admin_broadcast.ready_alert", &[]), false).await;
        event
            .edit(tr(
                "admin_broadcast.ready",
                &[
                    ("job_id", &job_id),
                    ("sent", &fmt_int_commas(sent)),
                    ("remaining", &fmt_int_commas(remaining)),
                ],
            ))
            .buttons(vec![
                vec![InlineButton::inline(
                    tr("admin_broadcast.confirm_button", &[]),
                    format!("broadcast_confirm:{job_id}"),
                )],
                vec![InlineButton::inline(
                    tr("common.back", &[]),
                    "broadcast_incomplete_list",
                )],
            ])
            .await?;
    } else if data.starts_with("broadcast_job_delete:") {
        let job_id = int_part(data, 1)?;
        if jobs::delete_job(db, job_id).await {
            event
                .answer_text(tr("admin_broadcast.deleted_alert", &[]))
                .alert(false)
                .await?;
            event
                .edit(tr("admin_broadcast.deleted", &[]))
                .buttons(vec![vec![InlineButton::inline(
                    tr("common.back", &[]),
                    "broadcast_incomplete_list",
                )]])
                .await?;
        } else {
            event
                .answer_alert(tr("admin_broadcast.delete_failed", &[]))
                .await?;
        }
    } else if data == "broadcast_menu_back" {
        state::set_step(ctx, sender_id, states::PANEL_STEP).await;
        event.edit(tr("admin_broadcast.back_to_menu", &[])).await?;
    }
    Ok(())
}

async fn edit_monitor(
    ctx: &Ctx,
    message: MonitorMessage,
    text: String,
    buttons: Option<InlineRows>,
    context: &str,
) {
    let mut edit = message.edit(ctx, text);
    if let Some(buttons) = buttons {
        edit = edit.buttons(buttons);
    }
    match edit.await {
        Ok(()) => {}
        Err(err) if not_modified(&err) => {}
        Err(err) => tracing::error!("{context}: {err}"),
    }
}

async fn monitor_broadcast_status(ctx: &Ctx, message: MonitorMessage, job_id: i64, _admin_id: i64) {
    let db = &ctx.app.db;
    let mut seen_running = false;
    let mut monitor_id_saved = false;

    loop {
        let Some(status) = manager().get_status(ctx, job_id).await else {
            break;
        };
        let job_status = status
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        if job_status == "queued" || job_status == "pending_confirm" {
            let Some(job) = jobs::get_job(db, job_id).await else {
                break;
            };
            let status_text = if job_status == "queued" {
                let active_job = jobs::get_active_job(db).await;
                let queue_position = jobs::get_queue_position(db, job_id).await;
                let job_mode = mode_label(&job.target_mode);
                let mut active = None;
                if let Some(active_job) = active_job {
                    let active_status = manager().get_status(ctx, active_job.id).await;
                    let active_mode = mode_label(&active_job.target_mode);
                    let active_progress = active_status
                        .map(|status| status_float(&status, "progress_percent"))
                        .unwrap_or(0.0);
                    active = Some((active_mode, active_progress));
                }
                texts::queue_status_text(
                    job_id,
                    &job_mode,
                    job.total_targets,
                    queue_position,
                    active.as_ref().map(|(mode, progress)| (mode.as_str(), *progress)),
                )
            } else {
                tr("admin_broadcast.starting", &[])
            };
            edit_monitor(
                ctx,
                message,
                status_text,
                None,
                "Error updating queued broadcast message",
            )
            .await;
        } else if ["done", "canceled", "failed"].contains(&job_status.as_str()) {
            let final_text = texts::final_status_text(&status);
            if let Err(err) = message.edit(ctx, final_text).await {
                tracing::error!("Error editing final broadcast message: {err}");
            }
            if job_status == "done" {
                jobs::delete_job(db, job_id).await;
                tracing::info!("Broadcast job {job_id} deleted after showing final message");
            }
            break;
        } else {
            let just_started = job_status == "running" && !seen_running;
            if job_status == "running" {
                seen_running = true;
            }
            let status_text = texts::running_status_text(&status, just_started);
            let buttons = keyboards::monitor_status_buttons(job_id, job_status == "paused");
            edit_monitor(
                ctx,
                message,
                status_text,
                Some(buttons),
                "Error updating status message",
            )
            .await;
        }

        if !monitor_id_saved {
            persist_monitor_message_id(ctx, job_id, message.id).await;
            monitor_id_saved = true;
        }
        tokio::time::sleep(Duration::from_secs(BROADCAST_MONITOR_POLL_SECONDS)).await;
    }
}

fn callback_filter(event: &CallbackEvent) -> bool {
    event.is_private() && event.data().starts_with(b"broadcast_")
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(CallbackFilter::new().func_sync(callback_filter), callback_handler)?;
    Ok(())
}
