use async_trait::async_trait;
use pgb_domain::repo::user as user_repo;

use super::{Middleware, MiddlewareContext, StopPipeline};
use crate::framework::EventCommon;

pub struct BanCheckMiddleware;

#[async_trait]
impl Middleware for BanCheckMiddleware {
    fn name(&self) -> &'static str {
        "ban_check"
    }

    fn priority(&self) -> i32 {
        30
    }

    fn applies(&self, ctx: &MiddlewareContext) -> bool {
        if ctx.is_admin || ctx.user_id.unwrap_or_default() == 0 {
            return false;
        }
        !(ctx.is_newmessage() && (ctx.is_channel || !ctx.is_private))
    }

    async fn before(&self, ctx: &mut MiddlewareContext) -> anyhow::Result<()> {
        let user_id = ctx.user_id.unwrap_or_default();
        let status = user_repo::get_user_status(&ctx.event.ctx().app.db, user_id).await?;
        if status.as_deref() == Some("ban") {
            return Err(StopPipeline.into());
        }
        Ok(())
    }
}
