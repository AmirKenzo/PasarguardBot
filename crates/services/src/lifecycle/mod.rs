use pgb_domain::db::json_truthy;
use pgb_domain::format::{DateInput, timestamp_to_persian_expiry};
use pgb_domain::models::Panels;
use pgb_domain::repo::panels::default_renewal_settings;
use pgb_domain::repo::services::py_int_str;
use pgb_domain::repo::user::set_user_status;
use pgb_panel::{Credential, PanelClient, PanelResult, shared_http_client};
use pgb_telegram::{ParseMode, TextMessage, TgError};
use serde_json::{Map, Value};

use crate::Ctx;

pub mod expiration;
pub mod low_volume;
pub mod trial_end;

pub(crate) const LOG_OTHER: &str = "other";

pub const DEFAULT_EXPIRED_GRACE_DAYS: i64 = 3;
pub const MIN_EXPIRED_GRACE_DAYS: i64 = 1;
pub const MAX_EXPIRED_GRACE_DAYS: i64 = 365;

pub fn renewal_settings(panel: Option<&Panels>) -> Map<String, Value> {
    let mut settings = default_renewal_settings();
    if let Some(Value::Object(raw)) = panel.map(|panel| &panel.renewal_settings) {
        for (key, value) in raw {
            settings.insert(key.clone(), value.clone());
        }
    }
    settings
}

fn renewal_flag(panel: Option<&Panels>, key: &str, default: bool) -> bool {
    renewal_settings(panel).get(key).map_or(default, json_truthy)
}

pub fn panel_webhook_notifications_enabled(panel: &Panels) -> bool {
    panel.kind().supports_webhook() && renewal_flag(Some(panel), "webhook_notifications_enabled", false)
}

pub fn panel_expired_auto_delete_enabled(panel: &Panels) -> bool {
    renewal_flag(Some(panel), "expired_auto_delete_enabled", true)
}

fn normalize_expired_grace_days(value: Option<&Value>) -> i64 {
    let days = match value {
        Some(Value::Bool(flag)) => i64::from(*flag),
        Some(Value::Number(number)) => match number.as_i64() {
            Some(days) => days,
            None if number.as_u64().is_some() => MAX_EXPIRED_GRACE_DAYS,
            None => {
                let float = number.as_f64().unwrap_or(0.0).trunc();
                float.clamp(MIN_EXPIRED_GRACE_DAYS as f64, MAX_EXPIRED_GRACE_DAYS as f64) as i64
            }
        },
        Some(Value::String(text)) => match py_int_str(text) {
            Some(days) => days,
            None => return DEFAULT_EXPIRED_GRACE_DAYS,
        },
        _ => return DEFAULT_EXPIRED_GRACE_DAYS,
    };
    days.clamp(MIN_EXPIRED_GRACE_DAYS, MAX_EXPIRED_GRACE_DAYS)
}

pub fn panel_expired_grace_days(panel: Option<&Panels>) -> i64 {
    normalize_expired_grace_days(renewal_settings(panel).get("expired_grace_days"))
}

pub(crate) fn panel_api(panel: &Panels) -> PanelResult<PanelClient> {
    Ok(PanelClient::new(
        panel.kind(),
        shared_http_client()?,
        &panel.base_url,
        Credential::from_token(panel.cookie.clone()),
    ))
}

// `false` is tried again on the next run; a user who can no longer be reached counts as notified.
pub(crate) async fn notify_user(
    ctx: &Ctx,
    job: &str,
    user_id: Option<i64>,
    text: &str,
    mode: ParseMode,
) -> bool {
    let Some(user_id) = user_id else {
        tracing::error!("{job} notify failed: the service has no owner");
        return false;
    };
    let status = match ctx.tg.send_message(user_id, &TextMessage::new(text, mode)).await {
        Ok(_) => return true,
        Err(TgError::FloodWait { seconds }) => {
            tracing::warn!("{job} notify FloodWait user={user_id} seconds={seconds}");
            return false;
        }
        Err(TgError::InputUserDeactivated) => "DeleteAccount",
        Err(TgError::UserIsBlocked) => "BlockedBot",
        Err(err) => {
            tracing::error!("{job} notify failed for {user_id}: {err}");
            return false;
        }
    };
    if let Err(err) = set_user_status(&ctx.app.db, user_id, status, None, None).await {
        tracing::error!("cannot set status {status} for user {user_id}: {err}");
    }
    true
}

pub(crate) fn persian_expiry(timestamp: i64) -> anyhow::Result<String> {
    Ok(timestamp_to_persian_expiry(DateInput::Timestamp(
        timestamp as f64,
    ))?)
}

pub(crate) fn py_opt(value: Option<i64>) -> String {
    value.map_or_else(|| "None".to_string(), |value| value.to_string())
}
