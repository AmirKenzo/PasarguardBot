use pgb_core::i18n::tr;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::future::Future;
use std::sync::LazyLock;

use async_trait::async_trait;
use pgb_domain::repo::settings as settings_repo;
use pgb_telegram::markup::Button;
use serde_json::Value;
use tokio::sync::Mutex;

use super::antiflood::now_seconds;
use super::{Middleware, MiddlewareContext, StopPipeline};
use crate::framework::{AnyEvent, EventCommon, HandlerResult};

const NOTIFIED_TTL_SECONDS: f64 = 600.0;

static OFFLINE_NOTIFIED: LazyLock<Mutex<HashMap<String, f64>>> = LazyLock::new(Mutex::default);

fn is_private_chat(event: &AnyEvent) -> bool {
    !event.is_channel() && !event.is_group() && event.is_private()
}

fn notification_event_id(event: &AnyEvent) -> Option<i64> {
    match event {
        AnyEvent::Message(e) => Some(i64::from(e.id())),
        AnyEvent::Callback(e) => Some(e.id()),
        _ => None,
    }
}

async fn clear_offline_notifications(user_id: i64) {
    let mut notified = OFFLINE_NOTIFIED.lock().await;
    if notified.is_empty() {
        return;
    }
    let prefix = format!("{user_id}_");
    let uid = user_id.to_string();
    notified.retain(|key, _| !key.starts_with(&prefix) && *key != uid);
}

async fn notify_bot_offline(event: &AnyEvent) {
    let user_id = event.sender_id();
    let key = match notification_event_id(event).filter(|&id| id != 0) {
        Some(event_id) => format!("{user_id}_{event_id}"),
        None => user_id.to_string(),
    };
    let should_send = {
        let mut notified = OFFLINE_NOTIFIED.lock().await;
        let now = now_seconds();
        let inserted = match notified.entry(key) {
            Entry::Occupied(_) => false,
            Entry::Vacant(slot) => {
                slot.insert(now);
                true
            }
        };
        if inserted {
            notified.retain(|_, at| now - *at <= NOTIFIED_TTL_SECONDS);
        }
        inserted
    };
    if let AnyEvent::Callback(callback) = event {
        let answer = if should_send {
            let message = tr("maintenance.message", &[]);
            let alert = if message.chars().count() <= 200 {
                message
            } else {
                tr("maintenance.alert", &[])
            };
            callback.answer_alert(alert).await
        } else {
            callback.answer().await
        };
        let _ = answer;
        return;
    }
    if !should_send {
        return;
    }
    if let AnyEvent::Message(message) = event {
        let tag = &event.ctx().app.config.admin_id_tag;
        let buttons = vec![Button::url(
            tr("maintenance.status_button", &[]),
            format!("https://t.me/{tag}"),
        )];
        let _ = message
            .reply(tr("maintenance.message", &[]))
            .buttons(buttons)
            .await;
    }
}

// `bot_mode` off is stored as false/0; anything else (or no settings row) means online.
fn bot_mode_off(value: Option<Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => !flag,
        Some(Value::Number(number)) => number.as_f64() == Some(0.0),
        _ => false,
    }
}

pub async fn block_if_bot_offline(event: &impl EventCommon) -> bool {
    let event = event.to_any();
    let user_id = event.sender_id();
    if user_id == 0 || event.bot().is_admin(user_id) {
        return false;
    }
    let settings = settings_repo::get_settings(&event.ctx().app.db).await;
    let offline = settings
        .as_deref()
        .is_some_and(|settings| bot_mode_off(settings.get("bot_mode")));
    if !offline {
        clear_offline_notifications(user_id).await;
        return false;
    }
    if !is_private_chat(&event) {
        return true;
    }
    notify_bot_offline(&event).await;
    true
}

pub fn bot_is_offline<E, F, Fut>(
    handler: F,
) -> impl Fn(E) -> crate::framework::BoxFut<HandlerResult> + Send + Sync + 'static
where
    E: EventCommon,
    F: Fn(E) -> Fut + Send + Sync + Clone + 'static,
    Fut: Future<Output = HandlerResult> + Send + 'static,
{
    move |event: E| {
        let handler = handler.clone();
        Box::pin(async move {
            if block_if_bot_offline(&event).await {
                return Ok(());
            }
            handler(event).await
        })
    }
}

pub struct MaintenanceMiddleware {
    callbacks_only: bool,
}

impl MaintenanceMiddleware {
    pub fn new(callbacks_only: bool) -> Self {
        Self { callbacks_only }
    }
}

#[async_trait]
impl Middleware for MaintenanceMiddleware {
    fn name(&self) -> &'static str {
        "maintenance"
    }

    fn priority(&self) -> i32 {
        20
    }

    fn applies(&self, ctx: &MiddlewareContext) -> bool {
        if ctx.is_admin {
            return false;
        }
        if self.callbacks_only && !ctx.is_callback() {
            return false;
        }
        ctx.user_id.unwrap_or_default() != 0
    }

    async fn before(&self, ctx: &mut MiddlewareContext) -> anyhow::Result<()> {
        if block_if_bot_offline(&ctx.event).await {
            return Err(StopPipeline.into());
        }
        Ok(())
    }
}
