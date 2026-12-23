use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use grammers_client::update::Update;
use grammers_tl_types as tl;

use pgb_core::i18n::{DEFAULT_LANGUAGE, current_language, with_language};
use pgb_domain::language::user_language;

use super::{
    Bot, BoxFut, CallbackEvent, CallbackFilter, ChatActionEvent, ChatActionFilter, EventCommon,
    HandlerResult, MessageEvent, MessageFilter, RawEvent, RawFilter, is_stop_propagation,
};

pub type Handler<E> = Arc<dyn Fn(E) -> BoxFut<HandlerResult> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HandlerId(u64);

enum RouteKind {
    Message(MessageFilter, Handler<MessageEvent>),
    Callback(CallbackFilter, Handler<CallbackEvent>),
    ChatAction(ChatActionFilter, Handler<ChatActionEvent>),
    Raw(RawFilter, Handler<RawEvent>),
}

struct Route {
    id: HandlerId,
    name: String,
    is_admin: bool,
    kind: RouteKind,
}

#[derive(Default)]
pub struct Router {
    routes: RwLock<Arc<Vec<Arc<Route>>>>,
    next_id: AtomicU64,
}

fn handler_name<F>() -> String {
    let full = std::any::type_name::<F>();
    let trimmed = full.trim_end_matches("::{{closure}}");
    trimmed.rsplit("::").next().unwrap_or(trimmed).to_string()
}

fn boxed<E, F, Fut>(handler: F) -> Handler<E>
where
    E: Send + 'static,
    F: Fn(E) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = HandlerResult> + Send + 'static,
{
    Arc::new(move |event| Box::pin(handler(event)))
}

impl Router {
    fn push<F>(&self, kind: RouteKind) -> HandlerId {
        let id = HandlerId(self.next_id.fetch_add(1, Ordering::Relaxed));
        let route = Arc::new(Route {
            id,
            name: handler_name::<F>(),
            is_admin: std::any::type_name::<F>().contains("::plugins::admin::"),
            kind,
        });
        let mut routes = self.routes.write().unwrap_or_else(|e| e.into_inner());
        let mut next = routes.as_ref().clone();
        next.push(route);
        *routes = Arc::new(next);
        id
    }

    pub fn on_message<F, Fut>(&self, filter: MessageFilter, handler: F) -> anyhow::Result<HandlerId>
    where
        F: Fn(MessageEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        filter.validate()?;
        Ok(self.push::<F>(RouteKind::Message(filter, boxed(handler))))
    }

    pub fn on_callback<F, Fut>(&self, filter: CallbackFilter, handler: F) -> anyhow::Result<HandlerId>
    where
        F: Fn(CallbackEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        filter.validate()?;
        Ok(self.push::<F>(RouteKind::Callback(filter, boxed(handler))))
    }

    pub fn on_chat_action<F, Fut>(&self, filter: ChatActionFilter, handler: F) -> HandlerId
    where
        F: Fn(ChatActionEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        self.push::<F>(RouteKind::ChatAction(filter, boxed(handler)))
    }

    pub fn on_raw<F, Fut>(&self, filter: RawFilter, handler: F) -> HandlerId
    where
        F: Fn(RawEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        self.push::<F>(RouteKind::Raw(filter, boxed(handler)))
    }

    pub fn remove(&self, id: HandlerId) -> bool {
        let mut routes = self.routes.write().unwrap_or_else(|e| e.into_inner());
        let before = routes.len();
        let next: Vec<Arc<Route>> = routes.iter().filter(|r| r.id != id).cloned().collect();
        let removed = next.len() != before;
        *routes = Arc::new(next);
        removed
    }

    pub fn len(&self) -> usize {
        self.snapshot().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn snapshot(&self) -> Arc<Vec<Arc<Route>>> {
        Arc::clone(&self.routes.read().unwrap_or_else(|e| e.into_inner()))
    }

    pub(crate) async fn dispatch(&self, bot: &Bot, update: Update) {
        let events = Events::build(bot, update);
        let lang = match events.sender_id() {
            Some(user_id) => user_language(&bot.ctx().app, user_id).await,
            None => DEFAULT_LANGUAGE,
        };
        with_language(lang, self.run_routes(events)).await;
    }

    pub async fn replay(&self, event: MessageEvent) {
        self.run_routes(Events {
            message: Some(event),
            callback: None,
            chat_action: None,
            raw: None,
        })
        .await;
    }

    async fn run_routes(&self, events: Events) {
        for route in self.snapshot().iter() {
            // Admin screens are only in Persian, so the words they share with user screens are too.
            let lang = if route.is_admin {
                DEFAULT_LANGUAGE
            } else {
                current_language()
            };
            let result = match &route.kind {
                RouteKind::Message(filter, handler) => match &events.message {
                    Some(event) => match filter.check(event).await {
                        Some(event) => run(handler, event, lang).await,
                        None => continue,
                    },
                    None => continue,
                },
                RouteKind::Callback(filter, handler) => match &events.callback {
                    Some(event) => match filter.check(event).await {
                        Some(event) => run(handler, event, lang).await,
                        None => continue,
                    },
                    None => continue,
                },
                RouteKind::ChatAction(filter, handler) => match &events.chat_action {
                    Some(event) if filter.check(event).await => run(handler, event.clone(), lang).await,
                    _ => continue,
                },
                RouteKind::Raw(filter, handler) => match &events.raw {
                    Some(event) if filter.check(event).await => run(handler, event.clone(), lang).await,
                    _ => continue,
                },
            };
            match result {
                Ok(()) => {}
                Err(err) if is_stop_propagation(&err) => {
                    tracing::debug!(
                        "Event handler \"{}\" stopped chain of propagation for event.",
                        route.name
                    );
                    break;
                }
                Err(err) => tracing::error!("Unhandled exception on {}: {err:?}", route.name),
            }
        }
    }
}

// Each handler runs as its own task so a panic is reported like an exception and the
// remaining handlers still get the update.
async fn run<E: Send + 'static>(handler: &Handler<E>, event: E, lang: &'static str) -> HandlerResult {
    match tokio::spawn(with_language(lang, handler(event))).await {
        Ok(result) => result,
        Err(err) if err.is_panic() => Err(anyhow::anyhow!("handler panicked: {err}")),
        Err(err) => Err(anyhow::anyhow!("handler task failed: {err}")),
    }
}

struct Events {
    message: Option<MessageEvent>,
    callback: Option<CallbackEvent>,
    chat_action: Option<ChatActionEvent>,
    raw: Option<RawEvent>,
}

impl Events {
    fn sender_id(&self) -> Option<i64> {
        if let Some(event) = &self.message {
            return event.sender_id_opt();
        }
        self.callback.as_ref().map(|event| event.sender_id())
    }

    fn build(bot: &Bot, update: Update) -> Self {
        let mut events = Self {
            message: None,
            callback: None,
            chat_action: None,
            raw: None,
        };
        let raw: Option<tl::enums::Update> = match update {
            Update::NewMessage(message) => {
                let raw = message.raw.clone();
                events.message = MessageEvent::new(bot.clone(), message.into_inner());
                Some(raw)
            }
            Update::CallbackQuery(query) => {
                let raw = query.raw.clone();
                events.callback = CallbackEvent::new(bot.clone(), query);
                Some(raw)
            }
            Update::InlineQuery(query) => Some(query.raw),
            Update::MessageEdited(message) => Some(message.raw),
            Update::MessageDeleted(deletion) => Some(deletion.raw),
            Update::InlineSend(send) => Some(send.raw),
            Update::GuestChatQuery(query) => Some(query.raw),
            Update::Raw(raw) => Some(raw.raw),
            _ => None,
        };
        if let Some(raw) = raw {
            events.chat_action = ChatActionEvent::from_update(bot.clone(), &raw);
            events.raw = Some(RawEvent::new(bot.clone(), raw));
        }
        events
    }
}
