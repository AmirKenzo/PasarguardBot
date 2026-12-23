use crate::models::router_models::WebhookEvent;

fn actor(event: &WebhookEvent) -> &str {
    event
        .by
        .as_ref()
        .map_or("System/Auto", |by| by.contact.username.as_str())
}

pub fn handle_user_created(event: &WebhookEvent) {
    tracing::info!("✅ User created: {}", event.username);
    let Some(user) = &event.user else {
        return;
    };
    tracing::info!("   User ID: {}", user.id);
    tracing::info!("   Status: {}", user.status);
    match user.data_limit.filter(|limit| *limit != 0) {
        Some(limit) => tracing::info!("   Data Limit: {limit} bytes"),
        None => tracing::info!("   Data Limit: Unlimited"),
    }
    match user.expire.as_ref().filter(|expire| expire.is_truthy()) {
        Some(expire) => tracing::info!("   Expire: {expire}"),
        None => tracing::info!("   Expire: Never"),
    }
    if user.subscription_url.is_empty() {
        tracing::info!("");
    } else {
        tracing::info!("   Subscription URL: {}", user.subscription_url);
    }
}

pub fn handle_user_updated(event: &WebhookEvent) {
    tracing::info!("🔄 User updated: {}", event.username);
    let Some(user) = &event.user else {
        return;
    };
    tracing::info!("   User ID: {}", user.id);
    tracing::info!("   Status: {}", user.status);
    tracing::info!("   Used Traffic: {} bytes", user.used_traffic);
    if let Some(limit) = user.data_limit.filter(|limit| *limit != 0) {
        tracing::info!("   Remaining Traffic: {} bytes", limit - user.used_traffic);
    }
}

pub fn handle_user_deleted(event: &WebhookEvent) {
    tracing::info!(
        "🗑️ User deleted: {} — Deleted by: {}",
        event.username,
        actor(event)
    );
}

pub fn handle_user_disabled(event: &WebhookEvent) {
    tracing::info!(
        "🚫 User disabled: {} — Disabled by: {}",
        event.username,
        actor(event)
    );
    if let Some(reason) = event.reason.as_deref().filter(|reason| !reason.is_empty()) {
        tracing::info!("   Reason: {reason}");
    }
    if let Some(user) = &event.user {
        tracing::info!("   Status: {}", user.status);
    }
}

pub fn handle_user_enabled(event: &WebhookEvent) {
    tracing::info!(
        "✅ User enabled: {} — Enabled by: {}",
        event.username,
        actor(event)
    );
    if let Some(user) = &event.user {
        tracing::info!("   Status: {}", user.status);
    }
}
