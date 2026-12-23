pub mod callback;
pub mod chat_action;
pub mod filters;
pub mod markup;
pub mod message;
pub mod outgoing;
pub mod peer;
pub mod raw;
pub mod router;
pub mod runner;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use pgb_services::Ctx;
use pgb_telegram::TelegramClient;

pub use callback::{AnswerBuilder, CallbackEvent};
pub use chat_action::ChatActionEvent;
pub use filters::{CallbackFilter, ChatActionFilter, MessageFilter, PatternMatch, RawFilter};
pub use markup::IntoMarkup;
pub use message::{FileInfo, MessageEvent};
pub use outgoing::{EditBuilder, EditTarget, SendBuilder, SentMessage};
pub use raw::RawEvent;
pub use router::{HandlerId, Router};

use crate::middlewares::MiddlewareManager;

pub type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

pub type HandlerResult = anyhow::Result<()>;

#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("StopPropagation")]
pub struct StopPropagation;

pub fn stop_propagation() -> HandlerResult {
    Err(StopPropagation.into())
}

pub fn is_stop_propagation(err: &anyhow::Error) -> bool {
    err.is::<StopPropagation>()
}

#[derive(Clone)]
pub struct Bot(Arc<BotInner>);

struct BotInner {
    ctx: Ctx,
    router: Router,
    middlewares: MiddlewareManager,
}

impl Bot {
    pub fn new(ctx: Ctx) -> Self {
        Self(Arc::new(BotInner {
            ctx,
            router: Router::default(),
            middlewares: MiddlewareManager::default(),
        }))
    }

    pub fn ctx(&self) -> &Ctx {
        &self.0.ctx
    }

    pub fn client(&self) -> &TelegramClient {
        &self.0.ctx.tg
    }

    pub fn router(&self) -> &Router {
        &self.0.router
    }

    pub fn middlewares(&self) -> &MiddlewareManager {
        &self.0.middlewares
    }

    pub fn is_admin(&self, user_id: i64) -> bool {
        self.0.ctx.app.config.admin_ids.contains(&user_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    NewMessage,
    Callback,
    ChatAction,
    Raw,
}

#[derive(Clone)]
pub enum AnyEvent {
    Message(MessageEvent),
    Callback(CallbackEvent),
    ChatAction(ChatActionEvent),
    Raw(RawEvent),
}

pub trait EventCommon: Clone + Send + Sync + 'static {
    fn bot(&self) -> &Bot;

    fn sender_id(&self) -> i64;

    fn chat_id(&self) -> i64;

    fn is_private(&self) -> bool;

    fn is_group(&self) -> bool;

    fn is_channel(&self) -> bool;

    fn to_any(&self) -> AnyEvent;

    fn ctx(&self) -> &Ctx {
        self.bot().ctx()
    }

    fn client(&self) -> &TelegramClient {
        self.bot().client()
    }

    fn kind(&self) -> EventKind {
        match self.to_any() {
            AnyEvent::Message(_) => EventKind::NewMessage,
            AnyEvent::Callback(_) => EventKind::Callback,
            AnyEvent::ChatAction(_) => EventKind::ChatAction,
            AnyEvent::Raw(_) => EventKind::Raw,
        }
    }
}

impl EventCommon for AnyEvent {
    fn bot(&self) -> &Bot {
        match self {
            Self::Message(e) => e.bot(),
            Self::Callback(e) => e.bot(),
            Self::ChatAction(e) => e.bot(),
            Self::Raw(e) => e.bot(),
        }
    }

    fn sender_id(&self) -> i64 {
        match self {
            Self::Message(e) => e.sender_id(),
            Self::Callback(e) => e.sender_id(),
            Self::ChatAction(e) => e.sender_id(),
            Self::Raw(e) => e.sender_id(),
        }
    }

    fn chat_id(&self) -> i64 {
        match self {
            Self::Message(e) => e.chat_id(),
            Self::Callback(e) => e.chat_id(),
            Self::ChatAction(e) => e.chat_id(),
            Self::Raw(e) => e.chat_id(),
        }
    }

    fn is_private(&self) -> bool {
        match self {
            Self::Message(e) => e.is_private(),
            Self::Callback(e) => e.is_private(),
            Self::ChatAction(e) => e.is_private(),
            Self::Raw(e) => e.is_private(),
        }
    }

    fn is_group(&self) -> bool {
        match self {
            Self::Message(e) => e.is_group(),
            Self::Callback(e) => e.is_group(),
            Self::ChatAction(e) => e.is_group(),
            Self::Raw(e) => e.is_group(),
        }
    }

    fn is_channel(&self) -> bool {
        match self {
            Self::Message(e) => e.is_channel(),
            Self::Callback(e) => e.is_channel(),
            Self::ChatAction(e) => e.is_channel(),
            Self::Raw(e) => e.is_channel(),
        }
    }

    fn to_any(&self) -> AnyEvent {
        self.clone()
    }
}
