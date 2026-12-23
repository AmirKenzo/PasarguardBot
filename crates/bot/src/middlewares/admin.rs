use async_trait::async_trait;
use serde_json::Value;

use super::{Middleware, MiddlewareContext};

pub struct AdminContextMiddleware;

#[async_trait]
impl Middleware for AdminContextMiddleware {
    fn name(&self) -> &'static str {
        "admin_context"
    }

    fn priority(&self) -> i32 {
        10
    }

    async fn before(&self, ctx: &mut MiddlewareContext) -> anyhow::Result<()> {
        ctx.extras.insert("is_admin".into(), Value::Bool(ctx.is_admin));
        Ok(())
    }
}
