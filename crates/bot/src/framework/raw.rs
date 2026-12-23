use std::sync::Arc;

use grammers_tl_types as tl;

use super::{AnyEvent, Bot, EventCommon};

#[derive(Clone)]
pub struct RawEvent {
    bot: Bot,
    update: Arc<tl::enums::Update>,
}

impl RawEvent {
    pub(crate) fn new(bot: Bot, update: tl::enums::Update) -> Self {
        Self {
            bot,
            update: Arc::new(update),
        }
    }

    pub fn update(&self) -> &tl::enums::Update {
        &self.update
    }
}

impl EventCommon for RawEvent {
    fn bot(&self) -> &Bot {
        &self.bot
    }

    fn sender_id(&self) -> i64 {
        0
    }

    fn chat_id(&self) -> i64 {
        0
    }

    fn is_private(&self) -> bool {
        false
    }

    fn is_group(&self) -> bool {
        false
    }

    fn is_channel(&self) -> bool {
        false
    }

    fn to_any(&self) -> AnyEvent {
        AnyEvent::Raw(self.clone())
    }
}
