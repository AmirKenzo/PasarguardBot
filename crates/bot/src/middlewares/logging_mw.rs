use async_trait::async_trait;

use super::{Middleware, MiddlewareContext};
use crate::framework::{AnyEvent, EventCommon};

const PREVIEW_CHARS: usize = 48;

pub struct LoggingMiddleware;

#[async_trait]
impl Middleware for LoggingMiddleware {
    fn name(&self) -> &'static str {
        "logging"
    }

    fn priority(&self) -> i32 {
        5
    }

    async fn before(&self, ctx: &mut MiddlewareContext) -> anyhow::Result<()> {
        if !ctx.event.ctx().app.config.log_middleware_debug {
            return Ok(());
        }
        let preview: String = match &ctx.event {
            AnyEvent::Callback(event) => String::from_utf8_lossy(event.data())
                .chars()
                .take(PREVIEW_CHARS)
                .collect(),
            AnyEvent::Message(event) => event.raw_text().chars().take(PREVIEW_CHARS).collect(),
            _ => String::new(),
        };
        tracing::debug!(
            target: "middleware.logging",
            kind = ctx.kind.as_str(),
            user_id = ?ctx.user_id,
            admin = ctx.is_admin,
            private = ctx.is_private,
            preview = ?(!preview.is_empty()).then_some(preview.as_str()),
            "Middleware event"
        );
        Ok(())
    }
}
