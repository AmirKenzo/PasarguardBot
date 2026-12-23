use std::future::Future;

use pgb_services::Ctx;

use crate::framework::{
    Bot, CallbackEvent, CallbackFilter, ChatActionEvent, ChatActionFilter, HandlerId, HandlerResult,
    MessageEvent, MessageFilter, RawEvent, RawFilter,
};

pub struct PluginContext<'a> {
    pub name: &'static str,
    bot: &'a Bot,
    handler_count: usize,
}

impl<'a> PluginContext<'a> {
    pub(crate) fn new(name: &'static str, bot: &'a Bot) -> Self {
        Self {
            name,
            bot,
            handler_count: 0,
        }
    }

    pub fn bot(&self) -> &Bot {
        self.bot
    }

    pub fn ctx(&self) -> &Ctx {
        self.bot.ctx()
    }

    pub fn handler_count(&self) -> usize {
        self.handler_count
    }

    pub fn on_message<F, Fut>(&mut self, filter: MessageFilter, handler: F) -> anyhow::Result<HandlerId>
    where
        F: Fn(MessageEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        let id = self.bot.router().on_message(filter, handler)?;
        self.handler_count += 1;
        Ok(id)
    }

    pub fn on_callback<F, Fut>(&mut self, filter: CallbackFilter, handler: F) -> anyhow::Result<HandlerId>
    where
        F: Fn(CallbackEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        let id = self.bot.router().on_callback(filter, handler)?;
        self.handler_count += 1;
        Ok(id)
    }

    pub fn on_chat_action<F, Fut>(&mut self, filter: ChatActionFilter, handler: F) -> HandlerId
    where
        F: Fn(ChatActionEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        self.handler_count += 1;
        self.bot.router().on_chat_action(filter, handler)
    }

    pub fn on_raw<F, Fut>(&mut self, filter: RawFilter, handler: F) -> HandlerId
    where
        F: Fn(RawEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        self.handler_count += 1;
        self.bot.router().on_raw(filter, handler)
    }
}
