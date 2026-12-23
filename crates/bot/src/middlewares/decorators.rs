use std::future::Future;

use crate::framework::{BoxFut, EventCommon, HandlerResult};

pub use super::maintenance::{block_if_bot_offline, bot_is_offline};

pub fn admin_only<E, F, Fut>(handler: F) -> impl Fn(E) -> BoxFut<HandlerResult> + Send + Sync + 'static
where
    E: EventCommon,
    F: Fn(E) -> Fut + Send + Sync + Clone + 'static,
    Fut: Future<Output = HandlerResult> + Send + 'static,
{
    move |event: E| {
        let handler = handler.clone();
        Box::pin(async move {
            if !event.bot().is_admin(event.sender_id()) {
                return Ok(());
            }
            handler(event).await
        })
    }
}
