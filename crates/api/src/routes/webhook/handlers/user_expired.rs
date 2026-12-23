use pgb_core::i18n::fa_with;
use pgb_domain::models::{Panels, Service};
use pgb_services::billing::direct_pay::bot_text;
use pgb_services::billing::panel_tools::{panel_client, require_panel_userid};
use pgb_services::lifecycle::{
    panel_expired_auto_delete_enabled, panel_expired_grace_days, panel_webhook_notifications_enabled,
};
use pgb_services::payments::support::log_type;
use pgb_services::{Ctx, LogText};

use super::super::helpers::{
    Mode, Notified, delete_service, find_service_by_username, notify_webhook_user, service_owner,
    update_service,
};
use crate::models::router_models::WebhookEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestEnd {
    Time,
    Volume,
}

async fn remove_from_panel(service: &Service, panel: &Panels) -> anyhow::Result<()> {
    let panel_userid = require_panel_userid(service)?;
    match panel_client(panel).remove_user_by_id(panel_userid).await {
        Err(err) if !err.is_not_found() => Err(err.into()),
        _ => Ok(()),
    }
}

pub async fn remove_test_service(
    ctx: &Ctx,
    service: &Service,
    panel: &Panels,
    end: TestEnd,
) -> anyhow::Result<()> {
    let owner = service_owner(service)?;
    if let Err(err) = remove_from_panel(service, panel).await {
        match end {
            TestEnd::Time => tracing::error!(
                "Failed to remove expired test service {} from panel: {err}",
                service.username
            ),
            TestEnd::Volume => tracing::error!(
                "Failed to remove test service (volume exhausted) {} from panel: {err}",
                service.username
            ),
        }
        return Ok(());
    }
    delete_service(ctx, service.code).await;
    let (notice, log) = match end {
        TestEnd::Time => {
            tracing::info!(
                "Expired test service {} (code {}) removed immediately",
                service.username,
                service.code
            );
            ("trial.expired_notice", "admin_logs.trial_expired")
        }
        TestEnd::Volume => {
            tracing::info!(
                "Test service {} (code {}) removed immediately (volume exhausted)",
                service.username,
                service.code
            );
            ("trial.used_up_notice", "admin_logs.trial_used_up")
        }
    };
    notify_webhook_user(
        ctx,
        owner,
        &fa_with(notice, &[("name", &service.username)]),
        Mode::Markdown,
    )
    .await;
    let log = LogText::t(
        log,
        &[
            ("code", &service.code),
            ("user_id", &owner),
            ("name", &service.username),
            ("panel", &panel.name),
        ],
    );
    ctx.enqueue_log_text(log_type::OTHER, log).await;
    Ok(())
}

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
        return remove_test_service(ctx, service, panel, TestEnd::Time).await;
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
