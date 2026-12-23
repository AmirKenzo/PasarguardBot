use hmac::{Hmac, Mac};
use pgb_domain::models::Panels;
use pgb_domain::repo::secrets::{SecretError, get_webhook_secret};
use sha2::Sha256;

use crate::Ctx;
use crate::payments::gateway_admin::url_parts;

const KEY_LENGTH: usize = 32;
const LAST_EVENT_TTL: u64 = 90 * 86_400;

pub fn webhook_key(panel_code: i64) -> Result<String, SecretError> {
    let secret = get_webhook_secret()?;
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length works");
    mac.update(format!("panel-webhook:{panel_code}").as_bytes());
    let mut key = hex::encode(mac.finalize().into_bytes());
    key.truncate(KEY_LENGTH);
    Ok(key)
}

pub fn has_own_webhook(panel: &Panels) -> bool {
    !panel.kind().webhook_events().is_empty()
}

pub fn webhook_url(webapp_url: &str, panel: &Panels) -> Option<String> {
    let (scheme, netloc) = url_parts(webapp_url.trim());
    if !has_own_webhook(panel) || scheme != "https" || netloc.is_empty() {
        return None;
    }
    let key = webhook_key(panel.code).ok()?;
    Some(format!(
        "https://{netloc}/api/webhook/{}/{}/{key}",
        panel.kind().as_str(),
        panel.code
    ))
}

fn last_event_key(ctx: &Ctx, panel_code: i64) -> String {
    ctx.app.redis.key(&format!("panel_webhook:last:{panel_code}"))
}

pub async fn remember_event(ctx: &Ctx, panel_code: i64, at: i64) {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return;
    };
    let saved: redis::RedisResult<()> = redis::cmd("SET")
        .arg(last_event_key(ctx, panel_code))
        .arg(at)
        .arg("EX")
        .arg(LAST_EVENT_TTL)
        .query_async(&mut conn)
        .await;
    if let Err(err) = saved {
        tracing::warn!("cannot save the last webhook time of panel {panel_code}: {err}");
    }
}

pub async fn last_event(ctx: &Ctx, panel_code: i64) -> Option<i64> {
    let mut conn = ctx.app.redis.get().await?;
    redis::cmd("GET")
        .arg(last_event_key(ctx, panel_code))
        .query_async(&mut conn)
        .await
        .ok()?
}
