use std::sync::{Arc, OnceLock};

use grammers_client::session::types::{PeerAuth, PeerId, PeerRef};
use grammers_tl_types as tl;
use pgb_telegram::format::{self, Entity};
use pgb_telegram::{TgError, UserInfo};

use super::filters::PatternMatch;
use super::outgoing::{EditBuilder, EditTarget, SendBuilder};
use super::peer::{marked_id, peer_user_info};
use super::{AnyEvent, Bot, EventCommon};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileInfo {
    pub name: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<i64>,
    pub is_photo: bool,
}

impl FileInfo {
    pub fn ext(&self) -> String {
        if self.is_photo {
            return ".jpg".into();
        }
        if let Some(name) = &self.name
            && let Some((_, ext)) = name.rsplit_once('.')
            && !ext.is_empty()
        {
            return format!(".{ext}");
        }
        self.mime_type
            .as_deref()
            .map(format::guess_extension)
            .unwrap_or_default()
    }
}

#[derive(Clone)]
pub struct MessageEvent {
    inner: Arc<Inner>,
    pattern_match: Option<Arc<PatternMatch>>,
    replayed: bool,
}

struct Inner {
    bot: Bot,
    raw: tl::types::Message,
    message: grammers_client::message::Message,
    chat_id: i64,
    sender_id: Option<i64>,
    text: OnceLock<String>,
}

impl MessageEvent {
    pub(crate) fn new(bot: Bot, message: grammers_client::message::Message) -> Option<Self> {
        let tl::enums::Message::Message(raw) = &message.raw else {
            return None;
        };
        let raw = raw.clone();
        let chat_id = marked_id(&raw.peer_id);
        let sender_id = match &raw.from_id {
            Some(from) => Some(marked_id(from)),
            None if raw.post || (!raw.out && matches!(raw.peer_id, tl::enums::Peer::User(_))) => {
                Some(chat_id)
            }
            None => None,
        };
        Some(Self {
            inner: Arc::new(Inner {
                bot,
                raw,
                message,
                chat_id,
                sender_id,
                text: OnceLock::new(),
            }),
            pattern_match: None,
            replayed: false,
        })
    }

    pub async fn fetch(bot: &Bot, chat_id: i64, id: i32) -> Result<Option<Self>, TgError> {
        let Some(user) = PeerId::user(chat_id) else {
            return Ok(None);
        };
        // Private messages are looked up by id alone, so no access hash is needed.
        let peer = PeerRef {
            id: user,
            auth: PeerAuth::default(),
        };
        let found = bot
            .client()
            .raw()
            .get_messages_by_id(peer, &[id])
            .await
            .map_err(TgError::from)?;
        let message = found.into_iter().flatten().next();
        Ok(message
            .and_then(|message| Self::new(bot.clone(), message))
            .map(|event| Self {
                replayed: true,
                ..event
            }))
    }

    pub fn replayed(&self) -> bool {
        self.replayed
    }

    pub(crate) fn set_pattern_match(&mut self, matched: PatternMatch) {
        self.pattern_match = Some(Arc::new(matched));
    }

    pub fn pattern_match(&self) -> Option<&PatternMatch> {
        self.pattern_match.as_deref()
    }

    pub fn message(&self) -> &tl::types::Message {
        &self.inner.raw
    }

    pub fn sender_id_opt(&self) -> Option<i64> {
        self.inner.sender_id
    }

    pub fn id(&self) -> i32 {
        self.inner.raw.id
    }

    pub fn message_id(&self) -> i32 {
        self.inner.raw.id
    }

    pub fn out(&self) -> bool {
        self.inner.raw.out
    }

    pub fn raw_text(&self) -> &str {
        &self.inner.raw.message
    }

    pub fn text(&self) -> &str {
        self.inner.text.get_or_init(|| {
            let raw = &self.inner.raw;
            let entities: Vec<Entity> = raw
                .entities
                .iter()
                .flatten()
                .filter_map(Entity::from_tl)
                .collect();
            format::custom::unparse(&raw.message, &entities).unwrap_or_else(|_| raw.message.clone())
        })
    }

    pub fn entities(&self) -> &[tl::enums::MessageEntity] {
        self.inner.raw.entities.as_deref().unwrap_or_default()
    }

    pub fn date(&self) -> i32 {
        self.inner.raw.date
    }

    pub fn fwd_from(&self) -> Option<&tl::types::MessageFwdHeader> {
        match self.inner.raw.fwd_from.as_ref()? {
            tl::enums::MessageFwdHeader::Header(header) => Some(header),
        }
    }

    pub fn reply_to_msg_id(&self) -> Option<i32> {
        match self.inner.raw.reply_to.as_ref()? {
            tl::enums::MessageReplyHeader::Header(header) => header.reply_to_msg_id,
            _ => None,
        }
    }

    pub fn grouped_id(&self) -> Option<i64> {
        self.inner.raw.grouped_id
    }

    pub fn via_bot_id(&self) -> Option<i64> {
        self.inner.raw.via_bot_id
    }

    pub fn media(&self) -> Option<&tl::enums::MessageMedia> {
        self.inner.raw.media.as_ref()
    }

    pub fn photo(&self) -> Option<&tl::types::Photo> {
        match self.media()? {
            tl::enums::MessageMedia::Photo(media) => match media.photo.as_ref()? {
                tl::enums::Photo::Photo(photo) => Some(photo),
                tl::enums::Photo::Empty(_) => None,
            },
            _ => None,
        }
    }

    pub fn document(&self) -> Option<&tl::types::Document> {
        match self.media()? {
            tl::enums::MessageMedia::Document(media) => match media.document.as_ref()? {
                tl::enums::Document::Document(document) => Some(document),
                tl::enums::Document::Empty(_) => None,
            },
            _ => None,
        }
    }

    pub fn contact(&self) -> Option<&tl::types::MessageMediaContact> {
        match self.media()? {
            tl::enums::MessageMedia::Contact(contact) => Some(contact),
            _ => None,
        }
    }

    pub fn file(&self) -> Option<FileInfo> {
        if let Some(photo) = self.photo() {
            let size = photo.sizes.iter().rev().find_map(|size| match size {
                tl::enums::PhotoSize::Size(s) => Some(i64::from(s.size)),
                tl::enums::PhotoSize::Progressive(s) => s.sizes.last().map(|&v| i64::from(v)),
                _ => None,
            });
            return Some(FileInfo {
                name: None,
                mime_type: Some("image/jpeg".into()),
                size,
                is_photo: true,
            });
        }
        let document = self.document()?;
        let name = document.attributes.iter().find_map(|attr| match attr {
            tl::enums::DocumentAttribute::Filename(f) => Some(f.file_name.clone()),
            _ => None,
        });
        Some(FileInfo {
            name,
            mime_type: Some(document.mime_type.clone()),
            size: Some(document.size),
            is_photo: false,
        })
    }

    pub fn respond(&self, text: impl Into<String>) -> SendBuilder {
        SendBuilder::new(self.client().clone(), self.inner.chat_id, text)
    }

    pub fn reply(&self, text: impl Into<String>) -> SendBuilder {
        self.respond(text).reply_to(Some(self.id()))
    }

    pub fn edit(&self, text: impl Into<String>) -> EditBuilder {
        EditBuilder::new(self.client().clone(), self.edit_target(), Some(text.into()))
    }

    fn edit_target(&self) -> EditTarget {
        EditTarget {
            chat_id: self.inner.chat_id,
            message_id: self.id(),
        }
    }

    pub async fn delete(&self) -> Result<(), TgError> {
        self.client()
            .delete_messages(self.inner.chat_id, &[self.id()], true)
            .await
    }

    pub async fn download_media(&self) -> Result<Option<Vec<u8>>, TgError> {
        match self.media() {
            Some(media) => Ok(Some(self.client().download_media(media).await?)),
            None => Ok(None),
        }
    }

    pub async fn get_sender(&self) -> Result<Option<UserInfo>, TgError> {
        if let Some(user) = peer_user_info(self.inner.message.sender()) {
            return Ok(Some(user));
        }
        match self.inner.sender_id {
            Some(id) if id > 0 => self.client().get_user(id).await.map(Some),
            _ => Ok(None),
        }
    }
}

impl EventCommon for MessageEvent {
    fn bot(&self) -> &Bot {
        &self.inner.bot
    }

    fn sender_id(&self) -> i64 {
        self.inner.sender_id.unwrap_or_default()
    }

    fn chat_id(&self) -> i64 {
        self.inner.chat_id
    }

    fn is_private(&self) -> bool {
        matches!(self.inner.raw.peer_id, tl::enums::Peer::User(_))
    }

    fn is_group(&self) -> bool {
        match self.inner.raw.peer_id {
            tl::enums::Peer::Chat(_) => true,
            tl::enums::Peer::Channel(_) => !self.inner.raw.post,
            tl::enums::Peer::User(_) => false,
        }
    }

    fn is_channel(&self) -> bool {
        matches!(self.inner.raw.peer_id, tl::enums::Peer::Channel(_))
    }

    fn to_any(&self) -> AnyEvent {
        AnyEvent::Message(self.clone())
    }
}
