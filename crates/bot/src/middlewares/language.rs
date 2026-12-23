use async_trait::async_trait;
use pgb_domain::language::choice_enabled;
use pgb_domain::repo::{settings as settings_repo, user as user_repo};

use super::antiflood::enforce_antiflood;
use super::maintenance::block_if_bot_offline;
use super::{Middleware, MiddlewareContext, StopPipeline};
use crate::framework::{AnyEvent, EventCommon};
use crate::shared::guards::language_gate::ask_language;

/// Asks someone the bot has never seen for their language. Runs before the channel lock, so
/// the lock already speaks it.
pub struct LanguageMiddleware;

#[async_trait]
impl Middleware for LanguageMiddleware {
    fn name(&self) -> &'static str {
        "language"
    }

    fn priority(&self) -> i32 {
        32
    }

    fn applies(&self, ctx: &MiddlewareContext) -> bool {
        ctx.is_private
            && ctx.user_id.unwrap_or_default() != 0
            && matches!(&ctx.event, AnyEvent::Message(message) if !message.replayed())
    }

    async fn before(&self, ctx: &mut MiddlewareContext) -> anyhow::Result<()> {
        let AnyEvent::Message(message) = &ctx.event else {
            return Ok(());
        };
        let db = &message.ctx().app.db;
        let settings = settings_repo::get_settings(db).await;
        if !choice_enabled(settings.as_deref())
            || user_repo::read_user(db, message.sender_id()).await?.is_some()
        {
            return Ok(());
        }
        if !ctx.is_admin {
            enforce_antiflood(ctx).await?;
        }
        if !block_if_bot_offline(&ctx.event).await {
            ask_language(message).await?;
        }
        Err(StopPipeline.into())
    }
}
