pub mod handlers;
pub mod helpers;
pub mod ir_gateways;
pub mod nx;
pub mod payment_page;
pub mod processor;
pub mod tonpays;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::handler::Handler;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use pgb_domain::repo::secrets::get_webhook_secret;
use serde_json::Value;

use crate::auth::webhook::{REDACTED_HEADERS, is_valid_secret};
use crate::error::HttpError;
use crate::extract::WEBHOOK_BODY_LIMIT;
use crate::json::{self, JsonError};
use crate::models::router_models::WebhookResponse;
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

use self::helpers::latin1_header;

pub fn router() -> Router {
    Router::new()
        .include(tonpays::router())
        .include(ir_gateways::router())
        .include(nx::router())
        .include(events())
}

fn events() -> Router {
    Router::new().post(
        "/webhook",
        handle_webhook.layer(DefaultBodyLimit::max(WEBHOOK_BODY_LIMIT)),
    )
}

fn reply(ok: bool, message: &str) -> Response {
    Json(WebhookResponse {
        ok,
        message: message.to_string(),
    })
    .into_response()
}

async fn handle_webhook(State(state): State<ApiState>, headers: HeaderMap, body: Bytes) -> Response {
    let debug = tracing::enabled!(tracing::Level::DEBUG);
    if debug {
        tracing::debug!("📥 WEBHOOK REQUEST RECEIVED");
        tracing::debug!("\n📋 HEADERS:");
        for (name, value) in &headers {
            let shown = if REDACTED_HEADERS.contains(&name.as_str()) {
                "***".to_string()
            } else {
                value.as_bytes().iter().map(|byte| *byte as char).collect()
            };
            tracing::debug!("  {name}: {shown}");
        }
    }

    let Some(signature) = latin1_header(&headers, "x-webhook-secret").filter(|s| !s.is_empty()) else {
        tracing::info!("\n❌ ERROR: Signature header missing");
        return HttpError::new(403, "Signature header missing").into_response();
    };
    if debug {
        tracing::debug!("\n🔐 Received header secret (masked)");
    }
    let expected = match get_webhook_secret() {
        Ok(secret) => secret,
        Err(err) => {
            tracing::error!("Failed to process webhook: {err}");
            return reply(false, "Error processing webhook");
        }
    };
    if !is_valid_secret(Some(&signature), Some(&expected)) {
        tracing::info!("❌ ERROR: Invalid shared secret");
        return HttpError::new(403, "Invalid shared secret").into_response();
    }
    if debug {
        tracing::debug!("✅ Webhook secret validated");
        tracing::debug!("\n📦 RAW BODY (bytes): {} bytes", body.len());
        let preview: String = hex::encode(&body).chars().take(100).collect();
        let more = if body.len() > 50 { "..." } else { "" };
        tracing::debug!("📦 RAW BODY (hex): {preview}{more}");
    }

    let payload = match json::loads(&body) {
        Ok(payload) => payload,
        Err(err @ JsonError::Decode { .. }) => {
            tracing::info!("\n❌ ERROR: Invalid JSON payload: {err}");
            return HttpError::new(400, "Invalid JSON payload").into_response();
        }
        Err(err) => {
            tracing::error!("Failed to process webhook: {err}");
            return reply(false, "Error processing webhook");
        }
    };
    if debug {
        tracing::debug!("\n📄 PARSED JSON:");
        tracing::debug!("{}", serde_json::to_string_pretty(&payload).unwrap_or_default());
    }

    let events = match payload {
        Value::Array(events) => {
            if debug {
                tracing::debug!("\n📊 Processing {} events:", events.len());
            }
            events
        }
        other => {
            tracing::info!("\n📊 Processing single event:");
            vec![other]
        }
    };

    let ctx = state.ctx().clone();
    let task = tokio::spawn(processor::process_webhook_events(ctx, events));
    tokio::spawn(async move {
        if let Err(err) = task.await
            && !err.is_cancelled()
        {
            tracing::error!("Background webhook processing failed: {err}");
        }
    });
    if debug {
        tracing::debug!("\n✅ Webhook accepted for background processing");
    }
    reply(true, "Webhook received successfully")
}
