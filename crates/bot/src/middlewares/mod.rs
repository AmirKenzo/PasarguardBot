pub mod admin;
pub mod antiflood;
pub mod ban;
pub mod channel_join;
pub mod decorators;
pub mod error_handler;
pub mod language;
pub mod logging_mw;
pub mod maintenance;

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use serde_json::{Map, Value};

use crate::framework::{
    AnyEvent, Bot, CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter,
    stop_propagation,
};

pub use admin::AdminContextMiddleware;
pub use antiflood::AntifloodMiddleware;
pub use ban::BanCheckMiddleware;
pub use channel_join::ChannelJoinMiddleware;
pub use error_handler::ErrorBoundaryMiddleware;
pub use language::LanguageMiddleware;
pub use logging_mw::LoggingMiddleware;
pub use maintenance::MaintenanceMiddleware;

pub const PIPELINE_NEWMESSAGE: &str = "newmessage_global";
pub const PIPELINE_CALLBACK: &str = "callback_global";

#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("StopPipeline")]
pub struct StopPipeline;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineKind {
    NewMessage,
    Callback,
    Other,
}

impl PipelineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NewMessage => "newmessage",
            Self::Callback => "callback",
            Self::Other => "other",
        }
    }
}

pub struct MiddlewareContext {
    pub event: AnyEvent,
    pub kind: PipelineKind,
    pub user_id: Option<i64>,
    pub is_admin: bool,
    pub is_private: bool,
    pub is_channel: bool,
    pub is_group: bool,
    pub event_id: Option<i64>,
    pub extras: Map<String, Value>,
}

impl MiddlewareContext {
    pub fn from_event(event: AnyEvent) -> Self {
        let (kind, user_id, event_id) = match &event {
            AnyEvent::Callback(e) => (PipelineKind::Callback, Some(e.sender_id()), Some(e.id())),
            AnyEvent::Message(e) => (
                PipelineKind::NewMessage,
                e.sender_id_opt(),
                Some(i64::from(e.id())),
            ),
            AnyEvent::ChatAction(_) | AnyEvent::Raw(_) => (PipelineKind::Other, None, None),
        };
        let is_admin = user_id.is_some_and(|id| id != 0 && event.bot().is_admin(id));
        Self {
            kind,
            user_id,
            is_admin,
            is_private: event.is_private(),
            is_channel: event.is_channel(),
            is_group: event.is_group(),
            event_id,
            extras: Map::new(),
            event,
        }
    }

    pub fn is_callback(&self) -> bool {
        self.kind == PipelineKind::Callback
    }

    pub fn is_newmessage(&self) -> bool {
        self.kind == PipelineKind::NewMessage
    }
}

#[async_trait]
pub trait Middleware: Send + Sync {
    fn name(&self) -> &'static str;

    fn priority(&self) -> i32 {
        100
    }

    fn applies(&self, _ctx: &MiddlewareContext) -> bool {
        true
    }

    async fn before(&self, ctx: &mut MiddlewareContext) -> anyhow::Result<()>;

    async fn after(&self, _ctx: &mut MiddlewareContext) -> anyhow::Result<()> {
        Ok(())
    }
}

type Chain = Vec<Arc<dyn Middleware>>;

#[derive(Default)]
pub struct MiddlewareManager {
    pipelines: RwLock<HashMap<String, Chain>>,
}

impl MiddlewareManager {
    pub fn register(&self, pipeline: &str, middleware: Arc<dyn Middleware>) {
        let mut pipelines = self.pipelines.write().unwrap_or_else(|e| e.into_inner());
        let chain = pipelines.entry(pipeline.to_string()).or_default();
        if chain.iter().any(|m| m.name() == middleware.name()) {
            tracing::debug!("Middleware {} already in pipeline {pipeline}", middleware.name());
            return;
        }
        chain.push(middleware);
        chain.sort_by_key(|m| m.priority());
    }

    pub fn register_many(&self, pipeline: &str, middlewares: Vec<Arc<dyn Middleware>>) {
        for middleware in middlewares {
            self.register(pipeline, middleware);
        }
    }

    pub fn get_chain(&self, pipeline: &str) -> Chain {
        self.pipelines
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(pipeline)
            .cloned()
            .unwrap_or_default()
    }

    pub async fn run_before(&self, ctx: &mut MiddlewareContext, pipeline: &str) -> Result<(), StopPipeline> {
        for middleware in self.get_chain(pipeline) {
            if !middleware.applies(ctx) {
                continue;
            }
            match middleware.before(ctx).await {
                Ok(()) => {}
                Err(err) if err.is::<StopPipeline>() => return Err(StopPipeline),
                Err(err) => tracing::error!(
                    "Middleware {} failed in pipeline {pipeline} (user={}): {err:?}",
                    middleware.name(),
                    ctx.user_id
                        .map_or_else(|| "None".to_string(), |id| id.to_string())
                ),
            }
        }
        Ok(())
    }
}

async fn execute_pipeline(event: AnyEvent, pipeline: &str) -> HandlerResult {
    let bot = event.bot().clone();
    let mut ctx = MiddlewareContext::from_event(event);
    match bot.middlewares().run_before(&mut ctx, pipeline).await {
        Ok(()) => Ok(()),
        Err(StopPipeline) => stop_propagation(),
    }
}

async fn middleware_newmessage_handler(event: MessageEvent) -> HandlerResult {
    execute_pipeline(AnyEvent::Message(event), PIPELINE_NEWMESSAGE).await
}

async fn middleware_callback_handler(event: CallbackEvent) -> HandlerResult {
    execute_pipeline(AnyEvent::Callback(event), PIPELINE_CALLBACK).await
}

pub fn register_global_middlewares(bot: &Bot) -> anyhow::Result<()> {
    crate::keyboards::home::install_home_markup_provider();
    let newmessage_chain: Chain = vec![
        Arc::new(ErrorBoundaryMiddleware),
        Arc::new(LoggingMiddleware),
        Arc::new(AdminContextMiddleware),
        Arc::new(BanCheckMiddleware),
        Arc::new(LanguageMiddleware),
        Arc::new(ChannelJoinMiddleware),
        Arc::new(AntifloodMiddleware),
    ];
    let callback_chain: Chain = vec![
        Arc::new(ErrorBoundaryMiddleware),
        Arc::new(LoggingMiddleware),
        Arc::new(AdminContextMiddleware),
        Arc::new(MaintenanceMiddleware::new(true)),
        Arc::new(BanCheckMiddleware),
        Arc::new(ChannelJoinMiddleware),
        Arc::new(AntifloodMiddleware),
    ];
    let (newmessage_len, callback_len) = (newmessage_chain.len(), callback_chain.len());

    let router = bot.router();
    router.on_message(MessageFilter::new().incoming(), middleware_newmessage_handler)?;
    router.on_callback(CallbackFilter::new(), middleware_callback_handler)?;

    let manager = bot.middlewares();
    manager.register_many(PIPELINE_NEWMESSAGE, newmessage_chain);
    manager.register_many(PIPELINE_CALLBACK, callback_chain);
    tracing::info!("[MIDDLEWARE] Pipeline ready | newmessage={newmessage_len} callback={callback_len}");
    Ok(())
}
