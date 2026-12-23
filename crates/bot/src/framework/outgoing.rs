use std::future::IntoFuture;

use grammers_tl_types as tl;
use pgb_telegram::{EditMessage, FileMessage, FileSource, ParseMode, TelegramClient, TextMessage, TgError};

use super::BoxFut;
use super::markup::IntoMarkup;

type BeforeSend = Box<dyn FnOnce() + Send>;

#[must_use = "a message is only sent when awaited"]
pub struct SendBuilder {
    client: TelegramClient,
    chat: i64,
    text: String,
    parse_mode: ParseMode,
    markup: Option<tl::enums::ReplyMarkup>,
    link_preview: bool,
    file: Option<FileSource>,
    force_document: bool,
    reply_to: Option<i32>,
    silent: bool,
    before: Option<BeforeSend>,
}

impl SendBuilder {
    pub fn new(client: TelegramClient, chat: i64, text: impl Into<String>) -> Self {
        Self {
            client,
            chat,
            text: text.into(),
            parse_mode: ParseMode::CustomMarkdown,
            markup: None,
            link_preview: true,
            file: None,
            force_document: false,
            reply_to: None,
            silent: false,
            before: None,
        }
    }

    pub(crate) fn before(mut self, hook: impl FnOnce() + Send + 'static) -> Self {
        self.before = Some(Box::new(hook));
        self
    }

    pub fn buttons(mut self, buttons: impl IntoMarkup) -> Self {
        self.markup = buttons.into_markup();
        self
    }

    pub fn parse_mode(mut self, mode: ParseMode) -> Self {
        self.parse_mode = mode;
        self
    }

    pub fn html(self) -> Self {
        self.parse_mode(ParseMode::Html)
    }

    pub fn plain(self) -> Self {
        self.parse_mode(ParseMode::Plain)
    }

    pub fn link_preview(mut self, enabled: bool) -> Self {
        self.link_preview = enabled;
        self
    }

    pub fn file(mut self, file: FileSource) -> Self {
        self.file = Some(file);
        self
    }

    pub fn force_document(mut self, value: bool) -> Self {
        self.force_document = value;
        self
    }

    pub fn reply_to(mut self, message_id: Option<i32>) -> Self {
        self.reply_to = message_id;
        self
    }

    pub fn silent(mut self, value: bool) -> Self {
        self.silent = value;
        self
    }

    pub async fn send(mut self) -> Result<SentMessage, TgError> {
        if let Some(hook) = self.before.take() {
            hook();
        }
        let id = match self.file {
            Some(file) => {
                let mut message = FileMessage::new(file, self.text, self.parse_mode);
                message.reply_to = self.reply_to;
                message.force_document = self.force_document;
                message.silent = self.silent;
                self.client
                    .send_file_with(self.chat, &message, self.markup)
                    .await?
            }
            None => {
                let mut message = TextMessage::new(self.text, self.parse_mode);
                message.link_preview = self.link_preview;
                message.reply_to = self.reply_to;
                message.silent = self.silent;
                self.client
                    .send_message_with(self.chat, &message, self.markup)
                    .await?
            }
        };
        Ok(SentMessage {
            client: self.client,
            chat_id: self.chat,
            id,
        })
    }
}

impl IntoFuture for SendBuilder {
    type Output = Result<SentMessage, TgError>;
    type IntoFuture = BoxFut<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.send())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EditTarget {
    pub chat_id: i64,
    pub message_id: i32,
}

#[must_use = "a message is only edited when awaited"]
pub struct EditBuilder {
    client: TelegramClient,
    target: EditTarget,
    edit: EditMessage,
    before: Option<BeforeSend>,
}

impl EditBuilder {
    pub fn new(client: TelegramClient, target: EditTarget, text: Option<String>) -> Self {
        Self {
            client,
            target,
            edit: EditMessage::new(text, ParseMode::CustomMarkdown),
            before: None,
        }
    }

    pub(crate) fn before(mut self, hook: impl FnOnce() + Send + 'static) -> Self {
        self.before = Some(Box::new(hook));
        self
    }

    pub fn buttons(mut self, buttons: impl IntoMarkup) -> Self {
        self.edit.markup = buttons.into_markup();
        self
    }

    pub fn parse_mode(mut self, mode: ParseMode) -> Self {
        self.edit.parse_mode = mode;
        self
    }

    pub fn html(self) -> Self {
        self.parse_mode(ParseMode::Html)
    }

    pub fn plain(self) -> Self {
        self.parse_mode(ParseMode::Plain)
    }

    pub fn link_preview(mut self, enabled: bool) -> Self {
        self.edit.link_preview = enabled;
        self
    }

    pub fn file(mut self, file: FileSource) -> Self {
        self.edit.file = Some(file);
        self
    }

    pub fn force_document(mut self, value: bool) -> Self {
        self.edit.force_document = value;
        self
    }

    pub async fn send(mut self) -> Result<(), TgError> {
        if let Some(hook) = self.before.take() {
            hook();
        }
        self.client
            .edit_message_with(self.target.chat_id, self.target.message_id, &self.edit)
            .await
    }
}

impl IntoFuture for EditBuilder {
    type Output = Result<(), TgError>;
    type IntoFuture = BoxFut<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.send())
    }
}

#[derive(Clone)]
pub struct SentMessage {
    client: TelegramClient,
    pub chat_id: i64,
    pub id: Option<i32>,
}

impl SentMessage {
    pub fn new(client: TelegramClient, chat_id: i64, id: Option<i32>) -> Self {
        Self { client, chat_id, id }
    }

    pub fn edit(&self, text: impl Into<String>) -> EditBuilder {
        EditBuilder::new(
            self.client.clone(),
            EditTarget {
                chat_id: self.chat_id,
                message_id: self.id.unwrap_or_default(),
            },
            Some(text.into()),
        )
    }

    pub async fn delete(&self) -> Result<(), TgError> {
        match self.id {
            Some(id) => self.client.delete_messages(self.chat_id, &[id], true).await,
            None => Ok(()),
        }
    }
}
