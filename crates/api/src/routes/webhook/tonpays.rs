use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use pgb_domain::models::Settings;
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::{settings as settings_repo, tonpays_invoices};
use pgb_services::Ctx;
use pgb_services::payments::support::{py_str, truthy};
use pgb_services::payments::tonpays::{MODE_CUSTOM, MODE_STANDARD, api_key_for, refresh_invoice};
use serde_json::Value;

use super::helpers::latin1_header;
use crate::auth::compare_digest_str;
use crate::error::{ApiError, HttpError};
use crate::json::{self, JsonError};
use crate::models::router_models::WebhookResponse;
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new().post("/payments/tonpays/callback", tonpays_callback)
}

pub fn verify_webhook_key(received: Option<&str>, settings: Option<&Settings>) -> anyhow::Result<bool> {
    let Some(received) = received.filter(|value| !value.is_empty()) else {
        return Ok(false);
    };
    let Some(settings) = settings else {
        return Ok(false);
    };
    for mode in [MODE_STANDARD, MODE_CUSTOM] {
        let expected = api_key_for(settings, mode);
        if !expected.is_empty() && compare_digest_str(py_strip(received), &expected)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub async fn refresh_by_invoice_id(ctx: &Ctx, invoice_id: &str) -> anyhow::Result<()> {
    if let Some(invoice) = tonpays_invoices::get_by_invoice_id(&ctx.app.db, invoice_id).await? {
        refresh_invoice(ctx, invoice).await?;
    }
    Ok(())
}

async fn tonpays_callback(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let settings = settings_repo::get_settings(&state.app.db).await;
    let received = latin1_header(&headers, "x-api-key");
    if !verify_webhook_key(received.as_deref(), settings.as_deref())? {
        return Err(HttpError::new(403, "Invalid API key").into());
    }
    let payload = match json::loads(&body) {
        Ok(payload) => payload,
        Err(JsonError::Decode { .. }) => {
            return Err(HttpError::new(400, "Invalid JSON payload").into());
        }
        Err(err) => return Err(ApiError::internal(err)),
    };
    let payload = match payload {
        Value::Object(map)
            if map.get("data").is_some_and(Value::is_object) && !map.contains_key("invoice_id") =>
        {
            map.get("data").cloned().unwrap_or_default()
        }
        other => other,
    };
    let invoice_id = match &payload {
        Value::Object(map) => match map.get("invoice_id") {
            Some(value) if truthy(value) => py_strip(&py_str(value)).to_string(),
            _ => String::new(),
        },
        _ => String::new(),
    };
    if invoice_id.is_empty() {
        return Err(HttpError::new(400, "invoice_id missing").into());
    }
    tracing::info!(
        "TonPays webhook: invoice={invoice_id} event={} delivery={}",
        latin1_header(&headers, "x-tonpays-event").unwrap_or_else(|| "None".into()),
        latin1_header(&headers, "x-tonpays-delivery-id").unwrap_or_else(|| "None".into())
    );
    let ctx = state.ctx().clone();
    tokio::spawn(async move {
        if let Err(err) = refresh_by_invoice_id(&ctx, &invoice_id).await {
            tracing::error!("TonPays webhook processing failed: {err:#}");
        }
    });
    Ok(Json(WebhookResponse {
        ok: true,
        message: "received".into(),
    })
    .into_response())
}
