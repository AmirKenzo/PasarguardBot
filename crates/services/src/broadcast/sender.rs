use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use pgb_core::i18n::tr;
use pgb_domain::models::BroadcastJob;
use pgb_domain::repo::user::set_user_status;
use pgb_telegram::{InlineKeyboard, ParseMode, TelegramClient, TextMessage, TgError};
use serde_json::Value;

use super::markup::deserialize_buttons;
use super::rich::{RichSendError, send_rich_message};
use super::tg;
use crate::Ctx;

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error(transparent)]
    Telegram(#[from] TgError),
    #[error("{0}")]
    Rich(String),
    #[error("{0}")]
    Invalid(String),
}

impl From<RichSendError> for SendError {
    fn from(err: RichSendError) -> Self {
        match err {
            RichSendError::Rejected(message) => Self::Rich(message),
            RichSendError::Telegram(err) => Self::Telegram(err),
        }
    }
}

impl SendError {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Telegram(err) => err.kind(),
            Self::Rich(_) => "RichMessageError",
            Self::Invalid(_) => "ValueError",
        }
    }
}

pub type Delivery = Result<(bool, &'static str), u32>;

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

fn json_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn message_ids(payload: &Value) -> Vec<i32> {
    payload
        .get("message_ids")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(json_i64)
                .filter_map(|id| i32::try_from(id).ok())
                .collect()
        })
        .unwrap_or_default()
}

fn message_text(message: &tg::Message) -> String {
    message.message.clone()
}

fn entities_of(message: &tg::Message) -> Option<Vec<grammers_tl_types::enums::MessageEntity>> {
    message.entities.clone().filter(|e| !e.is_empty())
}

trait Guard<T> {
    fn guard(&self) -> MutexGuard<'_, T>;
}

impl<T> Guard<T> for Mutex<T> {
    fn guard(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[derive(Default)]
pub struct BroadcastSender {
    source_messages: Mutex<HashMap<i64, Vec<tg::Message>>>,
    buttons: Mutex<HashMap<i64, Option<InlineKeyboard>>>,
}

impl BroadcastSender {
    pub fn clear_job_cache(&self, job_id: i64) {
        self.source_messages.guard().remove(&job_id);
        self.buttons.guard().remove(&job_id);
    }

    pub async fn send_test(&self, ctx: &Ctx, job: &BroadcastJob, admin_id: i64) -> (bool, String) {
        match self.send_payload(ctx, job, admin_id, "test send").await {
            Ok(()) => {
                tracing::info!("Test message sent to admin {admin_id} for job {}", job.id);
                (true, tr("broadcast.test_sent", &[]))
            }
            Err(SendError::Rich(message)) => {
                tracing::error!("Error sending test message: {message}");
                (false, message)
            }
            Err(err) => {
                tracing::error!("Error sending test message: {err}");
                (false, tr("broadcast.test_failed", &[]))
            }
        }
    }

    pub async fn send_to_user(&self, ctx: &Ctx, job: &BroadcastJob, user_id: i64) -> Delivery {
        let prefix = format!("Job {}", job.id);
        match self.send_payload(ctx, job, user_id, &prefix).await {
            Ok(()) => Ok((true, "ok")),
            Err(SendError::Telegram(TgError::UserIsBlocked)) => {
                tracing::warn!("🚫 [Job {}] User ID {user_id} blocked the bot", job.id);
                if job.target_mode != "banned_users" {
                    mark_status(ctx, user_id, "BlockedBot").await;
                }
                Ok((false, "blocked"))
            }
            Err(SendError::Telegram(TgError::InputUserDeactivated)) => {
                tracing::warn!(
                    "🗑️ [Job {}] User ID {user_id} account deleted/deactivated",
                    job.id
                );
                if job.target_mode != "banned_users" {
                    mark_status(ctx, user_id, "DeleteAccount").await;
                }
                Ok((false, "deleted"))
            }
            Err(SendError::Telegram(TgError::FloodWait { seconds })) => Err(seconds),
            Err(err) => {
                tracing::error!(
                    "❌ [Job {}] Error sending to user ID {user_id}: {}: {err}",
                    job.id,
                    err.kind()
                );
                self.handle_send_error(ctx, job, user_id, &err).await;
                Ok((false, "failed"))
            }
        }
    }

    async fn handle_send_error(&self, ctx: &Ctx, job: &BroadcastJob, user_id: i64, error: &SendError) {
        if job.target_mode == "banned_users" {
            return;
        }
        let text = error.to_string().to_lowercase();
        let blocked = matches!(error, SendError::Telegram(TgError::UserIsBlocked));
        let deactivated = matches!(error, SendError::Telegram(TgError::InputUserDeactivated));
        if text.contains("blocked") || blocked {
            mark_status(ctx, user_id, "BlockedBot").await;
        } else if text.contains("deactivated") || deactivated {
            mark_status(ctx, user_id, "DeleteAccount").await;
        }
    }

    fn buttons_for(&self, job: &BroadcastJob) -> Option<InlineKeyboard> {
        if job.id != 0
            && let Some(cached) = self.buttons.guard().get(&job.id)
        {
            return cached.clone();
        }
        let buttons = deserialize_buttons(job.payload_json.get("buttons"));
        if job.id != 0 {
            self.buttons.guard().insert(job.id, buttons.clone());
        }
        buttons
    }

    async fn source_messages(
        &self,
        client: &TelegramClient,
        job_id: i64,
        from_chat: i64,
        ids: &[i32],
    ) -> Result<Vec<tg::Message>, SendError> {
        if job_id != 0
            && let Some(cached) = self.source_messages.guard().get(&job_id)
        {
            return Ok(cached.clone());
        }
        let messages: Vec<tg::Message> = tg::get_messages(client, from_chat, ids)
            .await?
            .into_iter()
            .flatten()
            .collect();
        if messages.is_empty() {
            return Err(SendError::Invalid("Source broadcast message not found".into()));
        }
        if job_id != 0 {
            self.source_messages.guard().insert(job_id, messages.clone());
        }
        Ok(messages)
    }

    pub async fn copy_message_with_buttons(
        &self,
        ctx: &Ctx,
        job: &BroadcastJob,
        user_id: i64,
        from_chat: i64,
        ids: &[i32],
    ) -> Result<(), SendError> {
        let client = &ctx.tg;
        let messages = self.source_messages(client, job.id, from_chat, ids).await?;
        let buttons = self.buttons_for(job);

        if let [message] = messages.as_slice() {
            if tg::is_web_page(message.media.as_ref()) {
                // Web previews cannot be re-sent as a file; forwarding keeps the card and buttons.
                tg::forward(client, user_id, from_chat, &[message.id], true).await?;
                return Ok(());
            }
            let mut text = message_text(message);
            if text.is_empty() {
                text = tg::webpage_url(message);
            }
            let entities = entities_of(message);
            match &message.media {
                Some(media) if !tg::is_web_page(Some(media)) => {
                    let media = tg::input_media(media)?;
                    tg::send_media(client, user_id, media, &text, entities, buttons.as_ref()).await?;
                }
                _ => {
                    tg::send_text(client, user_id, &text, entities, buttons.as_ref(), true).await?;
                }
            }
            return Ok(());
        }

        let mut files = Vec::new();
        for message in &messages {
            if let Some(media) = &message.media
                && !tg::is_web_page(Some(media))
            {
                files.push(tg::input_media(media)?);
            }
        }
        let mut caption = messages
            .iter()
            .rev()
            .map(message_text)
            .find(|text| !text.is_empty())
            .unwrap_or_default();
        if caption.is_empty()
            && let Some(last) = messages.last()
        {
            caption = tg::webpage_url(last);
        }
        let entities = messages.iter().rev().find_map(entities_of);
        match files.len() {
            0 => {
                tg::send_text(client, user_id, &caption, entities, buttons.as_ref(), true).await?;
            }
            1 => {
                let media = files.remove(0);
                tg::send_media(client, user_id, media, &caption, entities, buttons.as_ref()).await?;
            }
            _ => tg::send_album(client, user_id, files, &caption, entities).await?,
        }
        Ok(())
    }

    async fn send_payload(
        &self,
        ctx: &Ctx,
        job: &BroadcastJob,
        user_id: i64,
        log_prefix: &str,
    ) -> Result<(), SendError> {
        let payload = &job.payload_json;
        let ids = message_ids(payload);
        let from_chat = payload
            .get("from_chat")
            .filter(|value| truthy(Some(value)))
            .and_then(json_i64);
        let buttons = self.buttons_for(job);

        if !ids.is_empty()
            && let Some(from_chat) = from_chat
        {
            if truthy(payload.get("is_forward")) {
                let keep_author = truthy(payload.get("keep_author"));
                tg::forward(&ctx.tg, user_id, from_chat, &ids, !keep_author).await?;
                return Ok(());
            }
            return self
                .copy_message_with_buttons(ctx, job, user_id, from_chat, &ids)
                .await;
        }

        if truthy(payload.get("text")) {
            let text = match payload.get("text") {
                Some(Value::String(text)) => text.clone(),
                Some(other) => other.to_string(),
                None => String::new(),
            };
            if payload.get("parse_mode").and_then(Value::as_str) == Some("rich") {
                send_rich_message(&ctx.tg, user_id, &text, buttons.as_ref(), true, true).await?;
                return Ok(());
            }
            let mut message = TextMessage::new(text, ParseMode::CustomMarkdown);
            message.buttons = buttons;
            ctx.tg.send_message(user_id, &message).await?;
            return Ok(());
        }

        tracing::error!("❌ [{log_prefix}] No valid content in payload for user ID {user_id}: {payload}");
        Err(SendError::Invalid("No valid broadcast payload content".into()))
    }
}

async fn mark_status(ctx: &Ctx, user_id: i64, status: &str) {
    if let Err(err) = set_user_status(&ctx.app.db, user_id, status, None, None).await {
        tracing::error!("Could not set status {status} for user {user_id}: {err}");
    }
}
