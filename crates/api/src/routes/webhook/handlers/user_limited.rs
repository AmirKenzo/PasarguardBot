use pgb_domain::models::{Panels, Service};
use pgb_services::Ctx;
use pgb_services::billing::direct_pay::bot_text;
use pgb_services::lifecycle::panel_webhook_notifications_enabled;
use pgb_services::lifecycle::trial_end::{TrialEnd, notify_trial_ended};

use super::super::helpers::{
    Mode, Notified, find_service_by_username, notify_webhook_user, service_owner, update_service,
};
use crate::models::router_models::WebhookEvent;

pub async fn handle_user_limited(ctx: &Ctx, event: &WebhookEvent) -> anyhow::Result<()> {
    tracing::warn!("⚠️ User limited (data exhausted): {}", event.username);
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

    if service.is_test == Some(true) {
        let owner = (service.code, service.username.as_str(), service.id);
        notify_trial_ended(ctx, owner, Some(&panel), TrialEnd::Data, Some(user.used_traffic)).await;
        return Ok(());
    }

    let Some(limit) = user.data_limit.filter(|limit| *limit != 0) else {
        return Ok(());
    };
    if user.used_traffic < limit {
        return Ok(());
    }
    tracing::warn!(
        "🚨 DATA EXHAUSTED - User {} has used all their data!",
        event.username
    );
    notify_used_up(ctx, &service, &panel).await
}

pub async fn notify_used_up(ctx: &Ctx, service: &Service, panel: &Panels) -> anyhow::Result<()> {
    if service.is_test == Some(true) {
        let owner = (service.code, service.username.as_str(), service.id);
        notify_trial_ended(ctx, owner, Some(panel), TrialEnd::Data, None).await;
        return Ok(());
    }
    let owner = service_owner(service)?;

    let message = bot_text(ctx, owner, "webhook_notification_data_exhausted")
        .await
        .replace("{service_code}", &service.code.to_string())
        .replace("{config_name}", &service.username);
    if notify_webhook_user(ctx, owner, &message, Mode::Html).await == Notified::Sent {
        tracing::info!(
            "✅ Data exhaustion notification sent to user {owner} for service {}",
            service.code
        );
    }
    // Always set, or the low volume job sends it again every minute.
    update_service(ctx, service.code, vec![("low_volume_notified", true.into())]).await;
    Ok(())
}
