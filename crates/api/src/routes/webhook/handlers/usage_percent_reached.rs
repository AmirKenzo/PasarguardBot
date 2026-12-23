use pgb_domain::format::{PyNum, format_size};
use pgb_domain::models::Service;
use pgb_services::Ctx;
use pgb_services::billing::direct_pay::bot_text;
use pgb_services::lifecycle::panel_webhook_notifications_enabled;

use super::super::helpers::{
    Mode, Notified, find_service_by_username, notify_webhook_user, service_owner, update_service,
};
use crate::models::router_models::WebhookEvent;

pub async fn handle_usage_percent_reached(ctx: &Ctx, event: &WebhookEvent) -> anyhow::Result<()> {
    tracing::info!(
        "📊 Usage percent reached: {}, usage_percent: {}%",
        event.username,
        event
            .used_percent
            .map_or_else(|| "None".to_string(), pgb_domain::pyfmt::float_repr)
    );
    let Some(user) = &event.user else {
        tracing::warn!("No user data in webhook event for {}", event.username);
        return Ok(());
    };
    let Some((service, panel)) = find_service_by_username(ctx, &event.username).await else {
        tracing::warn!("Service not found for username: {}", event.username);
        return Ok(());
    };
    if !panel_webhook_notifications_enabled(&panel) {
        tracing::info!(
            "Webhook notifications disabled for panel {}, skipping",
            panel.code
        );
        return Ok(());
    }

    let used_percent = event.used_percent.unwrap_or(0.0);
    let remaining = user.data_limit.unwrap_or(0) - user.used_traffic;
    notify_low_volume(ctx, &service, remaining, used_percent).await
}

pub async fn notify_low_volume(
    ctx: &Ctx,
    service: &Service,
    remaining: i64,
    used_percent: f64,
) -> anyhow::Result<()> {
    let remaining_text = format_size(Some(PyNum::Int(remaining)), 2);
    let owner = service_owner(service)?;
    let message = bot_text(ctx, owner, "webhook_notification_low_data")
        .await
        .replace("{remaining_volume}", &remaining_text)
        .replace("{service_code}", &service.code.to_string())
        .replace("{config_name}", &service.username);

    let notified = notify_webhook_user(ctx, owner, &message, Mode::Html).await;
    if notified == Notified::Sent {
        tracing::info!(
            "✅ Low data notification sent to user {owner} for service {} ({used_percent:.1}% used)",
            service.code
        );
    }
    if notified != Notified::Failed {
        update_service(ctx, service.code, vec![("low_volume_notified", true.into())]).await;
    }
    Ok(())
}
