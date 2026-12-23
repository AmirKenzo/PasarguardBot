use std::future::IntoFuture;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use grammers_client::update::CallbackQuery;
use grammers_tl_types as tl;
use pgb_telegram::{TgError, UserInfo};

use super::filters::PatternMatch;
use super::outgoing::{EditBuilder, EditTarget, SendBuilder};
use super::peer::{is_channel_id, marked_id, peer_is_group, peer_user_info};
use super::{AnyEvent, Bot, BoxFut, EventCommon};

#[derive(Clone)]
pub struct CallbackEvent {
    inner: Arc<Inner>,
    pattern_match: Option<Arc<PatternMatch>>,
}

struct Inner {
    bot: Bot,
    query: CallbackQuery,
    query_id: i64,
    user_id: i64,
    data: Vec<u8>,
    chat_instance: i64,
    chat_id: i64,
    message_id: i32,
    answered: AtomicBool,
}

impl CallbackEvent {
    pub(crate) fn new(bot: Bot, query: CallbackQuery) -> Option<Self> {
        let tl::enums::Update::BotCallbackQuery(update) = &query.raw else {
            return None;
        };
        let query_id = update.query_id;
        let user_id = update.user_id;
        let data = update.data.clone().unwrap_or_default();
        let chat_instance = update.chat_instance;
        let chat_id = marked_id(&update.peer);
        let message_id = update.msg_id;
        Some(Self {
            inner: Arc::new(Inner {
                bot,
                query,
                query_id,
                user_id,
                data,
                chat_instance,
                chat_id,
                message_id,
                answered: AtomicBool::new(false),
            }),
            pattern_match: None,
        })
    }

    pub(crate) fn set_pattern_match(&mut self, matched: PatternMatch) {
        self.pattern_match = Some(Arc::new(matched));
    }

    pub fn pattern_match(&self) -> Option<&PatternMatch> {
        self.pattern_match.as_deref()
    }

    pub fn data(&self) -> &[u8] {
        &self.inner.data
    }

    pub fn data_str(&self) -> String {
        String::from_utf8_lossy(&self.inner.data).into_owned()
    }

    pub fn id(&self) -> i64 {
        self.inner.query_id
    }

    pub fn query_id(&self) -> i64 {
        self.inner.query_id
    }

    pub fn message_id(&self) -> i32 {
        self.inner.message_id
    }

    pub fn chat_instance(&self) -> i64 {
        self.inner.chat_instance
    }

    pub fn raw(&self) -> &tl::enums::Update {
        &self.inner.query.raw
    }

    pub fn answer(&self) -> AnswerBuilder {
        AnswerBuilder {
            event: self.clone(),
            message: None,
            alert: false,
            url: None,
            cache_time: 0,
        }
    }

    pub fn answer_text(&self, text: impl Into<String>) -> AnswerBuilder {
        self.answer().message(text)
    }

    pub fn answer_alert(&self, text: impl Into<String>) -> AnswerBuilder {
        self.answer().message(text).alert(true)
    }

    fn spawn_answer(&self) -> impl FnOnce() + Send + 'static {
        let event = self.clone();
        move || {
            tokio::spawn(async move {
                if let Err(err) = event.answer().send().await {
                    tracing::debug!("callback answer failed: {err}");
                }
            });
        }
    }

    pub fn respond(&self, text: impl Into<String>) -> SendBuilder {
        SendBuilder::new(self.client().clone(), self.inner.chat_id, text).before(self.spawn_answer())
    }

    pub fn reply(&self, text: impl Into<String>) -> SendBuilder {
        self.respond(text).reply_to(Some(self.inner.message_id))
    }

    pub fn edit(&self, text: impl Into<String>) -> EditBuilder {
        EditBuilder::new(self.client().clone(), self.edit_target(), Some(text.into()))
            .before(self.spawn_answer())
    }

    pub fn edit_markup(&self) -> EditBuilder {
        EditBuilder::new(self.client().clone(), self.edit_target(), None).before(self.spawn_answer())
    }

    fn edit_target(&self) -> EditTarget {
        EditTarget {
            chat_id: self.inner.chat_id,
            message_id: self.inner.message_id,
        }
    }

    pub async fn delete(&self) -> Result<(), TgError> {
        (self.spawn_answer())();
        self.client()
            .delete_messages(self.inner.chat_id, &[self.inner.message_id], true)
            .await
    }

    pub async fn get_message(&self) -> Result<Option<tl::enums::Message>, TgError> {
        let chat = if is_channel_id(self.inner.chat_id) {
            self.inner.chat_id
        } else {
            0
        };
        match self.client().get_messages(chat, &[self.inner.message_id]).await {
            Ok(messages) => Ok(messages.into_iter().next().flatten()),
            Err(TgError::EntityNotFound(_)) => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub async fn get_sender(&self) -> Result<Option<UserInfo>, TgError> {
        if let Some(user) = peer_user_info(self.inner.query.sender()) {
            return Ok(Some(user));
        }
        self.client().get_user(self.inner.user_id).await.map(Some)
    }
}

impl EventCommon for CallbackEvent {
    fn bot(&self) -> &Bot {
        &self.inner.bot
    }

    fn sender_id(&self) -> i64 {
        self.inner.user_id
    }

    fn chat_id(&self) -> i64 {
        self.inner.chat_id
    }

    fn is_private(&self) -> bool {
        self.inner.chat_id >= 0
    }

    fn is_group(&self) -> bool {
        if is_channel_id(self.inner.chat_id) {
            return peer_is_group(self.inner.query.peer()).unwrap_or(false);
        }
        self.inner.chat_id < 0
    }

    fn is_channel(&self) -> bool {
        is_channel_id(self.inner.chat_id)
    }

    fn to_any(&self) -> AnyEvent {
        AnyEvent::Callback(self.clone())
    }
}

#[must_use = "the answer is only sent when awaited"]
pub struct AnswerBuilder {
    event: CallbackEvent,
    message: Option<String>,
    alert: bool,
    url: Option<String>,
    cache_time: i32,
}

impl AnswerBuilder {
    pub fn message(mut self, text: impl Into<String>) -> Self {
        self.message = Some(text.into());
        self
    }

    pub fn alert(mut self, alert: bool) -> Self {
        self.alert = alert;
        self
    }

    pub fn url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    pub fn cache_time(mut self, seconds: i32) -> Self {
        self.cache_time = seconds;
        self
    }

    pub async fn send(self) -> Result<(), TgError> {
        if self.event.inner.answered.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        self.event
            .client()
            .answer_callback_query(
                self.event.inner.query_id,
                self.message.as_deref(),
                self.alert,
                self.url.as_deref(),
                self.cache_time,
            )
            .await
            .map(drop)
    }
}

impl IntoFuture for AnswerBuilder {
    type Output = Result<(), TgError>;
    type IntoFuture = BoxFut<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.send())
    }
}
