use axum::http::HeaderMap;
use pgb_core::send_queue::Outgoing;
use pgb_domain::db::SqlValue;
use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::services;
use pgb_domain::repo::user::set_user_status;
use pgb_services::Ctx;
pub use pgb_telegram::format::escape_html as html_escape;
use pgb_telegram::{ParseMode, TextMessage, TgError};

pub fn latin1_header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .map(|value| value.as_bytes().iter().map(|byte| *byte as char).collect())
}

pub async fn find_service_by_username(ctx: &Ctx, username: &str) -> Option<(Service, Panels)> {
    services::get_service_and_panel_by_username(&ctx.app.db, username).await
}

pub fn service_owner(service: &Service) -> anyhow::Result<i64> {
    service
        .id
        .ok_or_else(|| anyhow::anyhow!("service {} has no owner", service.code))
}

pub async fn update_service(ctx: &Ctx, code: i64, values: Vec<(&str, SqlValue)>) {
    services::update_service(&ctx.app.db, code, values).await;
}

pub async fn delete_service(ctx: &Ctx, code: i64) {
    services::delete_service(&ctx.app.db, code).await;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Html,
    Markdown,
}

impl Mode {
    fn outgoing(self, message: &str) -> Outgoing {
        match self {
            Self::Html => Outgoing::html(message),
            Self::Markdown => Outgoing::markdown(message),
        }
    }

    fn direct(self) -> ParseMode {
        match self {
            Self::Html => ParseMode::Html,
            Self::Markdown => ParseMode::Markdown,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Notified {
    Sent,
    Unreachable,
    Failed,
}

pub async fn notify_webhook_user(ctx: &Ctx, user_id: i64, message: &str, mode: Mode) -> Notified {
    if ctx.enqueue_user(user_id, mode.outgoing(message)).await {
        return Notified::Sent;
    }
    let sent = ctx
        .tg
        .send_message(user_id, &TextMessage::new(message, mode.direct()))
        .await;
    match sent {
        Ok(_) => Notified::Sent,
        Err(TgError::FloodWait { seconds }) => {
            tracing::warn!("webhook notify FloodWait user={user_id} seconds={seconds}");
            Notified::Unreachable
        }
        Err(TgError::InputUserDeactivated) => {
            mark_status(ctx, user_id, "DeleteAccount").await;
            Notified::Unreachable
        }
        Err(TgError::UserIsBlocked) => {
            mark_status(ctx, user_id, "BlockedBot").await;
            Notified::Unreachable
        }
        Err(err) => {
            tracing::error!("webhook notify failed user={user_id}: {err}");
            Notified::Failed
        }
    }
}

async fn mark_status(ctx: &Ctx, user_id: i64, status: &str) {
    if let Err(err) = set_user_status(&ctx.app.db, user_id, status, None, None).await {
        tracing::error!("webhook notify failed user={user_id}: {err}");
    }
}
