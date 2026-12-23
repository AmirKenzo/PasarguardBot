use std::future::Future;

use pgb_domain::language::user_language;
use pgb_services::Ctx;

use crate::framework::{BoxFut, CallbackEvent, HandlerResult};
use crate::middlewares::maintenance::block_if_bot_offline;

pub mod balance;
pub mod games;
pub mod gift_codes;
pub mod help;
pub mod language;
pub mod miniapp;
pub mod navigation;
pub mod payment;
pub mod profile;
pub mod referral_earnings;
pub mod reseller;
pub mod services;
pub mod settings;
pub mod shop;
pub mod start;
pub mod support;
pub mod trial;

pub async fn user_lang(ctx: &Ctx, user_id: i64) -> &'static str {
    user_language(&ctx.app, user_id).await
}

pub fn offline_callback<F, Fut>(
    handler: F,
) -> impl Fn(CallbackEvent) -> BoxFut<HandlerResult> + Clone + Send + Sync + 'static
where
    F: Fn(CallbackEvent) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = HandlerResult> + Send + 'static,
{
    move |event: CallbackEvent| {
        let handler = handler.clone();
        Box::pin(async move {
            if block_if_bot_offline(&event).await {
                return Ok(());
            }
            handler(event).await
        })
    }
}
