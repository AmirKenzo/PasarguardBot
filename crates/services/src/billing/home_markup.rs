use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use grammers_tl_types as tl;
use pgb_telegram::{ParseMode, TextMessage};

use crate::Ctx;

#[async_trait]
pub trait HomeMarkupProvider: Send + Sync {
    async fn home_markup(&self, ctx: &Ctx, user_id: i64) -> anyhow::Result<tl::enums::ReplyMarkup>;
}

static PROVIDER: OnceLock<Arc<dyn HomeMarkupProvider>> = OnceLock::new();

pub fn set_home_markup_provider(provider: Arc<dyn HomeMarkupProvider>) {
    if PROVIDER.set(provider).is_err() {
        tracing::warn!("home markup provider already installed");
    }
}

async fn home_markup(ctx: &Ctx, user_id: i64) -> Option<tl::enums::ReplyMarkup> {
    let provider = PROVIDER.get()?;
    match provider.home_markup(ctx, user_id).await {
        Ok(markup) => Some(markup),
        Err(err) => {
            tracing::warn!("failed to build home keyboard for {user_id}: {err:#}");
            None
        }
    }
}

pub async fn send_with_home_keyboard(ctx: &Ctx, user_id: i64, text: &str) -> anyhow::Result<()> {
    let markup = home_markup(ctx, user_id).await;
    let message = TextMessage::new(text, ParseMode::CustomMarkdown);
    ctx.tg.send_message_with(user_id, &message, markup).await?;
    Ok(())
}
