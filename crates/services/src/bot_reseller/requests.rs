use pgb_core::i18n::fa;
use pgb_domain::models::BotResellerGrant;
use pgb_domain::models::consts::bot_reseller::{GRANT_APPROVED, GRANT_PENDING};
use pgb_domain::repo::bot_reseller as repo;
use pgb_domain::repo::settings;

use super::notify::log_event;
use super::users::{ResellerError, ResellerResult};
use crate::{Ctx, LogText};

pub fn already_pending_message() -> &'static str {
    fa("bot_reseller_users.already_pending")
}

pub async fn sale_open(ctx: &Ctx) -> bool {
    let Some(settings) = settings::get_settings(&ctx.app.db).await else {
        return false;
    };
    if !settings.flag("sale_mode") {
        return false;
    }
    if settings.get("bot_reseller_sale_mode").is_some() && !settings.flag("bot_reseller_sale_mode") {
        return false;
    }
    repo::has_sale_services(&ctx.app.db).await.unwrap_or(false)
}

pub async fn request_service(
    ctx: &Ctx,
    telegram_id: i64,
    service_id: i64,
) -> ResellerResult<BotResellerGrant> {
    let db = &ctx.app.db;
    let service = repo::get_service(db, service_id)
        .await?
        .filter(|service| service.sale_enabled)
        .ok_or_else(|| ResellerError::refused(fa("bot_reseller_users.not_on_sale")))?;
    let reseller = repo::ensure_reseller(db, telegram_id)
        .await?
        .ok_or_else(|| ResellerError::refused(fa("bot_reseller_users.request_not_saved")))?;
    let (grant, reason) = repo::request_grant(db, reseller.id, service.id).await;
    match reason.as_deref() {
        Some(GRANT_PENDING) => return Err(ResellerError::refused(already_pending_message())),
        Some(GRANT_APPROVED) => {
            return Err(ResellerError::refused(fa("bot_reseller_users.already_active")));
        }
        _ => {}
    }
    let grant = grant.ok_or_else(|| ResellerError::refused(fa("bot_reseller_users.request_not_saved")))?;
    log_event(
        ctx,
        LogText::t(
            "admin_logs.bot_reseller_requested",
            &[("user_id", &telegram_id), ("service", &service.name)],
        ),
    )
    .await;
    Ok(grant)
}
