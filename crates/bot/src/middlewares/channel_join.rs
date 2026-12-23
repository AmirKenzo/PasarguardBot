use async_trait::async_trait;
use pgb_core::i18n::{current_language, tr};
use pgb_domain::format::dates::time_date;
use pgb_domain::models::Channel;
use pgb_domain::repo::user as user_repo;
use pgb_services::channel_gate::get_not_joined_channels;
use pgb_telegram::TgError;
use pgb_telegram::markup::Button;

use super::{Middleware, MiddlewareContext, StopPipeline};
use crate::framework::{AnyEvent, EventCommon, MessageEvent};
use crate::shared::guards::language_gate::LANGUAGE_PREFIX;

pub const CHECK_JOIN_CALLBACK: &str = "Check_join";
pub const RESERVED_START_PARAMS: [&str; 3] = ["buy", "free", "charge"];

pub fn get_message_text(event: &AnyEvent) -> String {
    match event {
        AnyEvent::Message(message) => {
            let text = message.text();
            let text = if text.is_empty() { message.raw_text() } else { text };
            text.trim().to_string()
        }
        _ => String::new(),
    }
}

pub fn parse_start_param(message: &str) -> Option<String> {
    let text = message.trim();
    if !text.to_lowercase().starts_with("/start") {
        return None;
    }
    let mut parts = text.splitn(2, char::is_whitespace);
    parts.next();
    let rest = parts.next()?.trim();
    (!rest.is_empty()).then(|| rest.to_string())
}

pub fn extract_start_param(event: &AnyEvent) -> Option<String> {
    parse_start_param(&get_message_text(event))
}

pub fn is_reserved_start_param(param: Option<&str>) -> bool {
    param.is_some_and(|p| RESERVED_START_PARAMS.contains(&p.trim().to_lowercase().as_str()))
}

pub fn is_reserved_start_deeplink(event: &AnyEvent) -> bool {
    is_reserved_start_param(extract_start_param(event).as_deref())
}

pub fn build_channel_join_buttons(not_joined: &[Channel]) -> Vec<Vec<Button>> {
    let mut rows: Vec<Vec<Button>> = not_joined
        .iter()
        .map(|channel| vec![Button::url(channel.title.clone(), channel.link.clone())])
        .collect();
    if let Ok(button) = Button::inline(tr("channel_gate.joined_button", &[]), CHECK_JOIN_CALLBACK) {
        rows.push(vec![button]);
    }
    rows
}

pub async fn ensure_channel_membership(event: &impl EventCommon, is_callback: bool) -> anyhow::Result<bool> {
    let event = event.to_any();
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let not_joined = get_not_joined_channels(&ctx, user_id, false).await?;
    if not_joined.is_empty() {
        return Ok(true);
    }

    let now = time_date(None)?;
    user_repo::add_user(
        &ctx.app.db,
        user_id,
        "start",
        Some(now.stamp),
        Some(current_language()),
    )
    .await?;

    let text = tr("channel_gate.message", &[("date", &now.mf)]);
    let buttons = build_channel_join_buttons(&not_joined);

    match &event {
        AnyEvent::Callback(callback) if is_callback => {
            if let Err(err) = callback.answer_alert(tr("channel_gate.alert", &[])).await {
                tracing::debug!("Could not answer blocked callback for user {user_id}: {err}");
            }
            crate::framework::SendBuilder::new(ctx.tg.clone(), user_id, text)
                .buttons(buttons)
                .html()
                .await?;
        }
        AnyEvent::Callback(callback) => {
            callback.respond(text).buttons(buttons).html().await?;
        }
        AnyEvent::Message(message) => {
            reply(message, text, buttons).await?;
        }
        _ => anyhow::bail!("unsupported event for the channel gate"),
    }
    Ok(false)
}

async fn reply(message: &MessageEvent, text: String, buttons: Vec<Vec<Button>>) -> Result<(), TgError> {
    message.reply(text).buttons(buttons).html().await.map(drop)
}

pub struct ChannelJoinMiddleware;

#[async_trait]
impl Middleware for ChannelJoinMiddleware {
    fn name(&self) -> &'static str {
        "channel_join"
    }

    fn priority(&self) -> i32 {
        35
    }

    fn applies(&self, ctx: &MiddlewareContext) -> bool {
        if ctx.is_admin || ctx.user_id.unwrap_or_default() == 0 {
            return false;
        }
        if ctx.is_newmessage() && (ctx.is_channel || !ctx.is_private) {
            return false;
        }
        match &ctx.event {
            AnyEvent::Callback(callback) => {
                callback.data() != CHECK_JOIN_CALLBACK.as_bytes()
                    && !callback.data().starts_with(LANGUAGE_PREFIX.as_bytes())
            }
            AnyEvent::Message(_) => {
                is_reserved_start_deeplink(&ctx.event)
                    || !get_message_text(&ctx.event).to_lowercase().starts_with("/start")
            }
            _ => false,
        }
    }

    async fn before(&self, ctx: &mut MiddlewareContext) -> anyhow::Result<()> {
        if ensure_channel_membership(&ctx.event, ctx.is_callback()).await? {
            return Ok(());
        }
        Err(StopPipeline.into())
    }
}
