use std::sync::Arc;

use grammers_tl_types as tl;
use pgb_services::Ctx;
use pgb_telegram::{ParseMode, TgError};

use crate::framework::peer::marked_id;
use crate::plugins::PluginContext;
use crate::shared::utils::api::sleep_flood_wait;

const MAX_FLOOD_RETRIES: usize = 1;

pub fn setup(_kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    Ok(())
}

pub fn message_id(message: &tl::enums::Message) -> i32 {
    match message {
        tl::enums::Message::Message(m) => m.id,
        tl::enums::Message::Service(m) => m.id,
        tl::enums::Message::Empty(m) => m.id,
    }
}

pub fn message_peer(message: &tl::enums::Message) -> Option<&tl::enums::Peer> {
    match message {
        tl::enums::Message::Message(m) => Some(&m.peer_id),
        tl::enums::Message::Service(m) => Some(&m.peer_id),
        tl::enums::Message::Empty(m) => m.peer_id.as_ref(),
    }
}

pub fn message_chat_id(message: &tl::enums::Message) -> anyhow::Result<i64> {
    message_peer(message)
        .map(marked_id)
        .ok_or_else(|| anyhow::anyhow!("business message has no peer"))
}

pub fn peer_user_id(message: &tl::enums::Message) -> anyhow::Result<i64> {
    match message_peer(message) {
        Some(tl::enums::Peer::User(user)) => Ok(user.user_id),
        _ => Err(anyhow::anyhow!("'Peer' object has no attribute 'user_id'")),
    }
}

pub async fn invoke_business<R>(ctx: &Ctx, connection_id: &str, query: R) -> Result<R::Return, TgError>
where
    R: tl::RemoteCall + Clone,
{
    for attempt in 0..=MAX_FLOOD_RETRIES {
        let request = tl::functions::InvokeWithBusinessConnection {
            connection_id: connection_id.to_string(),
            query: query.clone(),
        };
        match ctx.tg.invoke(request).await {
            Err(TgError::FloodWait { seconds }) => {
                tracing::warn!("Telegram FloodWait wait_seconds={seconds} context=business_api");
                if attempt >= MAX_FLOOD_RETRIES || seconds > 20 {
                    return Err(TgError::FloodWait { seconds });
                }
                sleep_flood_wait(seconds, 1.0).await;
            }
            other => return other,
        }
    }
    Err(TgError::Invalid("invoke_business exhausted flood retries".into()))
}

pub fn edit_message_request(
    peer: tl::enums::InputPeer,
    id: i32,
    message: String,
    entities: Vec<tl::enums::MessageEntity>,
    reply_markup: Option<tl::enums::ReplyMarkup>,
    media: Option<tl::enums::InputMedia>,
    invert_media: bool,
) -> tl::functions::messages::EditMessage {
    tl::functions::messages::EditMessage {
        no_webpage: false,
        invert_media,
        peer,
        id,
        message: Some(message),
        media,
        reply_markup,
        entities: Some(entities),
        schedule_date: None,
        schedule_repeat_period: None,
        quick_reply_shortcut_id: None,
        rich_message: None,
    }
}

#[derive(Clone)]
pub struct BusinessMessage {
    ctx: Ctx,
    pub update: Arc<tl::types::UpdateBotNewBusinessMessage>,
    pub connection_id: String,
    pub peer_id: Option<tl::enums::Peer>,
    pub chat_id: i64,
    pub message_id: i32,
}

impl BusinessMessage {
    pub fn new(ctx: Ctx, update: Arc<tl::types::UpdateBotNewBusinessMessage>) -> anyhow::Result<Self> {
        let chat_id = message_chat_id(&update.message)?;
        Ok(Self {
            connection_id: update.connection_id.clone(),
            peer_id: message_peer(&update.message).cloned(),
            chat_id,
            message_id: message_id(&update.message),
            ctx,
            update,
        })
    }

    pub fn ctx(&self) -> &Ctx {
        &self.ctx
    }

    async fn chat_entity(&self) -> Result<tl::enums::InputPeer, TgError> {
        self.ctx.tg.resolve_peer(self.chat_id).await
    }

    async fn parse_text(
        &self,
        text: &str,
        parse_mode: Option<ParseMode>,
    ) -> Result<(String, Vec<tl::enums::MessageEntity>), TgError> {
        match parse_mode {
            None => Ok((text.to_string(), Vec::new())),
            Some(mode) => self.ctx.tg.prepare_text(text, mode).await,
        }
    }

    pub async fn edit_message(&self, text: &str) -> Result<(), TgError> {
        self.edit_message_with(text, None).await
    }

    pub async fn edit_message_with(
        &self,
        text: &str,
        buttons: Option<tl::enums::ReplyMarkup>,
    ) -> Result<(), TgError> {
        let entity = self.chat_entity().await?;
        let (message, entities) = self.parse_text(text, Some(ParseMode::CustomMarkdown)).await?;
        let request = edit_message_request(entity, self.message_id, message, entities, buttons, None, false);
        invoke_business(&self.ctx, &self.connection_id, request).await?;
        Ok(())
    }
}
