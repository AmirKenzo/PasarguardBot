use chrono::{Local, Utc};
use pgb_core::i18n::{fa, fa_with};
use pgb_core::time::now_secs;
use pgb_domain::format::dates::{from_timestamp, parse_iso};
use pgb_domain::models::Service;
use pgb_services::Ctx;
use pgb_services::billing::direct_pay::bot_text;
use pgb_services::lifecycle::panel_webhook_notifications_enabled;
use pgb_services::lifecycle::trial_end::trial_ended;

use super::super::helpers::{
    Mode, Notified, find_service_by_username, notify_webhook_user, service_owner, update_service,
};
use crate::models::router_models::{StrOrInt, WebhookEvent};

fn seconds_until(expire: &StrOrInt) -> Option<i64> {
    let micros = match expire {
        StrOrInt::Str(text) => match parse_iso(&text.replace('Z', "+00:00"))? {
            Ok(aware) => (aware.with_timezone(&Utc) - Utc::now()).num_microseconds()?,
            Err(naive) => (naive - Local::now().naive_local()).num_microseconds()?,
        },
        StrOrInt::Int(timestamp) => {
            let expire = from_timestamp(*timestamp as f64)?;
            (expire - Utc::now()).num_microseconds()?
        }
    };
    Some(micros / 1_000_000)
}

fn time_text(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let hours = seconds.rem_euclid(86_400).div_euclid(3_600);
    let minutes = seconds.rem_euclid(3_600).div_euclid(60);
    let mut parts = Vec::new();
    if days > 0 {
        parts.push(fa_with("format.days", &[("count", &days)]));
    }
    if hours > 0 {
        parts.push(fa_with("format.hours", &[("count", &hours)]));
    }
    if minutes > 0 || parts.is_empty() {
        parts.push(fa_with("format.minutes", &[("count", &minutes)]));
    }
    parts.join(fa("format.and"))
}

pub async fn handle_days_left_reached(ctx: &Ctx, event: &WebhookEvent) -> anyhow::Result<()> {
    tracing::info!(
        "⏳ Days left reached: {}, days_left: {}",
        event.username,
        event
            .days_left
            .map_or_else(|| "None".to_string(), |days| days.to_string())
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

    let fallback = event.days_left.unwrap_or(0) * 24 * 3600;
    let seconds = match user.expire.as_ref().filter(|expire| expire.is_truthy()) {
        Some(expire) => match seconds_until(expire) {
            Some(seconds) => seconds.max(0),
            None => {
                tracing::warn!("Failed to parse expire date: {expire}, using days_left fallback");
                fallback
            }
        },
        None => fallback,
    };

    notify_days_left(ctx, &service, seconds).await
}

pub async fn notify_days_left(ctx: &Ctx, service: &Service, seconds: i64) -> anyhow::Result<()> {
    if trial_ended(service, now_secs()) {
        return Ok(());
    }
    let owner = service_owner(service)?;
    let message = bot_text(ctx, owner, "webhook_notification_expiration_warning")
        .await
        .replace("{service_code}", &service.code.to_string())
        .replace("{config_name}", &service.username)
        .replace("{time_remaining}", &time_text(seconds));

    let notified = notify_webhook_user(ctx, owner, &message, Mode::Html).await;
    if notified == Notified::Sent {
        tracing::info!(
            "✅ Expiration notification queued for user {owner} for service {}",
            service.code
        );
    }
    if notified != Notified::Failed {
        update_service(ctx, service.code, vec![("expire_notified", true.into())]).await;
    }
    Ok(())
}
