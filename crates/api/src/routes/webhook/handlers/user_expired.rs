use pgb_domain::models::{Panels, Service};
use pgb_services::Ctx;
use pgb_services::billing::direct_pay::bot_text;
use pgb_services::lifecycle::trial_end::{TrialEnd, notify_trial_ended};
use pgb_services::lifecycle::{
    panel_expired_auto_delete_enabled, panel_expired_grace_days, panel_webhook_notifications_enabled,
};

use super::super::helpers::{
    Mode, Notified, find_service_by_username, notify_webhook_user, service_owner, update_service,
};
use crate::models::router_models::WebhookEvent;

pub async fn handle_user_expired(ctx: &Ctx, event: &WebhookEvent) -> anyhow::Result<()> {
    tracing::warn!("⏰ User expired: {}", event.username);
    if event.user.is_none() {
        tracing::warn!("No user data in webhook event for {}", event.username);
        return Ok(());
    }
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

    notify_expired(ctx, &service, &panel).await
}

pub async fn notify_expired(ctx: &Ctx, service: &Service, panel: &Panels) -> anyhow::Result<()> {
    if service.is_test == Some(true) {
        let owner = (service.code, service.username.as_str(), service.id);
        notify_trial_ended(ctx, owner, Some(panel), TrialEnd::Time, None).await;
        return Ok(());
    }

    let key = if panel_expired_auto_delete_enabled(panel) {
        "webhook_notification_expired"
    } else {
        "webhook_notification_expired_no_delete"
    };
    let owner = service_owner(service)?;
    let message = bot_text(ctx, owner, key)
        .await
        .replace("{service_code}", &service.code.to_string())
        .replace("{config_name}", &service.username)
        .replace("{grace_days}", &panel_expired_grace_days(Some(panel)).to_string());

    if notify_webhook_user(ctx, owner, &message, Mode::Html).await == Notified::Sent {
        tracing::info!(
            "✅ Expiration notification sent to user {owner} for service {}",
            service.code
        );
        update_service(ctx, service.code, vec![("expire_notified", true.into())]).await;
    }
    Ok(())
}
