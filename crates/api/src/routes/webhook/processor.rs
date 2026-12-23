use pgb_services::Ctx;
use serde_json::Value;

use super::handlers;
use crate::models::router_models::WebhookEvent;
use crate::validate::{self, Cx};

pub async fn process_webhook_events(ctx: Ctx, events: Vec<Value>) {
    for event_data in events {
        let outcome = match validate::run::<WebhookEvent>(&event_data, Cx::body()) {
            Ok(event) => handle_event(&ctx, &event).await,
            Err(errors) => Err(anyhow::anyhow!(
                "{} validation error(s) for WebhookEvent: {}",
                errors.len(),
                serde_json::to_string(&errors).unwrap_or_default()
            )),
        };
        if let Err(err) = outcome {
            tracing::error!("Failed to process webhook event: {err:#}");
            tracing::debug!("Event data: {event_data}");
        }
    }
}

pub async fn handle_event(ctx: &Ctx, event: &WebhookEvent) -> anyhow::Result<()> {
    match event.action.as_str() {
        "user_created" => handlers::status::handle_user_created(event),
        "user_updated" => handlers::status::handle_user_updated(event),
        "user_deleted" => handlers::status::handle_user_deleted(event),
        "user_limited" => return handlers::user_limited::handle_user_limited(ctx, event).await,
        "user_expired" => return handlers::user_expired::handle_user_expired(ctx, event).await,
        "user_disabled" => handlers::status::handle_user_disabled(event),
        "user_enabled" => handlers::status::handle_user_enabled(event),
        "reached_days_left" => {
            return handlers::days_left_reached::handle_days_left_reached(ctx, event).await;
        }
        "reached_usage_percent" => {
            return handlers::usage_percent_reached::handle_usage_percent_reached(ctx, event).await;
        }
        other => tracing::warn!("Unknown webhook action: {other}"),
    }
    Ok(())
}
