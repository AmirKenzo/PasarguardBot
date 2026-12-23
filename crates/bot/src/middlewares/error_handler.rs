use async_trait::async_trait;
use serde_json::Value;

use super::{Middleware, MiddlewareContext};

pub struct ErrorBoundaryMiddleware;

#[async_trait]
impl Middleware for ErrorBoundaryMiddleware {
    fn name(&self) -> &'static str {
        "error_boundary"
    }

    fn priority(&self) -> i32 {
        0
    }

    async fn before(&self, ctx: &mut MiddlewareContext) -> anyhow::Result<()> {
        ctx.extras
            .entry("pipeline_started".to_string())
            .or_insert(Value::Bool(true));
        Ok(())
    }
}
