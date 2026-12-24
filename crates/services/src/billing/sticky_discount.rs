use anyhow::Context as _;
use pgb_core::i18n::{fa, fa_with};
use pgb_core::time::now_secs;
use pgb_domain::format::dates::{DateInput, time_date};
use pgb_domain::models::DiscountCode;
use pgb_domain::repo::discount_codes;
use redis::aio::ConnectionManager;
use serde::{Deserialize, Serialize};

use crate::Ctx;

const DISCOUNT_PREFIX: &str = "discount_";
const ALL_USERS_KEY_SUFFIX: &str = "sticky_discount:all_users";
const MIN_TTL_SECONDS: i64 = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct StickyDiscount {
    pub code: String,
    pub discount_percentage: i64,
    pub expiration_date: i64,
    pub is_public: bool,
    pub usage_limit: i64,
    pub times_used: i64,
    pub set_at: i64,
}

fn user_key(ctx: &Ctx, user_id: i64) -> String {
    ctx.app.redis.key(&format!("sticky_discount:user:{user_id}"))
}

fn code_index_key(ctx: &Ctx, code: &str) -> String {
    ctx.app
        .redis
        .key(&format!("sticky_discount:code:{}", code.to_uppercase()))
}

fn all_users_key(ctx: &Ctx) -> String {
    ctx.app.redis.key(ALL_USERS_KEY_SUFFIX)
}

fn ttl_seconds(expiration_date: i64) -> i64 {
    (expiration_date - now_secs()).max(MIN_TTL_SECONDS)
}

fn deserialize(raw: &str) -> Option<StickyDiscount> {
    let data: StickyDiscount = serde_json::from_str(raw).ok()?;
    (!data.code.is_empty()).then_some(data)
}

fn sticky_from_discount(discount: &DiscountCode, set_at: i64) -> StickyDiscount {
    StickyDiscount {
        code: discount.code.to_uppercase(),
        discount_percentage: discount.discount_percentage,
        expiration_date: discount.expiration_date.unwrap_or(0),
        is_public: discount.is_public.unwrap_or(false),
        usage_limit: discount.usage_limit.unwrap_or(0),
        times_used: discount.times_used.unwrap_or(0),
        set_at,
    }
}

pub fn parse_discount_start_param(param: Option<&str>) -> Option<String> {
    let normalized = param?.trim();
    let rest = normalized.get(..DISCOUNT_PREFIX.len())?;
    if !rest.eq_ignore_ascii_case(DISCOUNT_PREFIX) {
        return None;
    }
    let code = normalized[DISCOUNT_PREFIX.len()..].trim();
    (!code.is_empty()).then(|| code.to_uppercase())
}

pub fn discounted_price(price: f64, discount_percentage: i64) -> i64 {
    let base = price as i64;
    (base as f64 - base as f64 * (discount_percentage as f64 / 100.0)) as i64
}

async fn connection(ctx: &Ctx) -> Option<ConnectionManager> {
    ctx.app.redis.get().await
}

async fn remove_user_from_indexes(ctx: &Ctx, conn: &mut ConnectionManager, user_id: i64, code: Option<&str>) {
    let _: redis::RedisResult<()> = redis::cmd("SREM")
        .arg(all_users_key(ctx))
        .arg(user_id.to_string())
        .query_async(conn)
        .await;
    if let Some(code) = code {
        let _: redis::RedisResult<()> = redis::cmd("SREM")
            .arg(code_index_key(ctx, code))
            .arg(user_id.to_string())
            .query_async(conn)
            .await;
    }
}

async fn read_payload(ctx: &Ctx, user_id: i64) -> Option<StickyDiscount> {
    let mut conn = connection(ctx).await?;
    let raw: Option<String> = redis::cmd("GET")
        .arg(user_key(ctx, user_id))
        .query_async(&mut conn)
        .await
        .ok()?;
    raw.as_deref().and_then(deserialize)
}

async fn write_payload(
    ctx: &Ctx,
    conn: &mut ConnectionManager,
    user_id: i64,
    payload: &StickyDiscount,
) -> anyhow::Result<()> {
    let json = serde_json::to_string(payload).context("serialize sticky discount")?;
    redis::cmd("SET")
        .arg(user_key(ctx, user_id))
        .arg(json)
        .arg("EX")
        .arg(ttl_seconds(payload.expiration_date))
        .query_async::<()>(conn)
        .await
        .context("store sticky discount")?;
    Ok(())
}

pub async fn clear_sticky_discount(ctx: &Ctx, user_id: i64, code: Option<&str>) {
    let Some(mut conn) = connection(ctx).await else {
        return;
    };
    let existing = match code {
        Some(code) => Some(code.to_uppercase()),
        None => read_payload(ctx, user_id).await.map(|d| d.code),
    };
    let _: redis::RedisResult<()> = redis::cmd("DEL")
        .arg(user_key(ctx, user_id))
        .query_async(&mut conn)
        .await;
    remove_user_from_indexes(ctx, &mut conn, user_id, existing.as_deref()).await;
}

// The last use also takes the code off everyone who had it applied.
pub async fn claim_discount_use(ctx: &Ctx, code: &str, user_id: i64) -> Result<(), &'static str> {
    let claim = discount_codes::claim_discount_use(&ctx.app.db, code, Some(user_id)).await;
    if claim.exhausted {
        clear_sticky_for_code(ctx, code).await;
    }
    if claim.claimed {
        return Ok(());
    }
    let refused = discount_codes::validate_discount_code(&ctx.app.db, code, Some(user_id)).await;
    Err(refused
        .err()
        .unwrap_or_else(|| fa("api_services.discount_used_up")))
}

pub async fn clear_sticky_for_code(ctx: &Ctx, code: &str) -> usize {
    let normalized = code.to_uppercase();
    let Some(mut conn) = connection(ctx).await else {
        return 0;
    };
    if normalized.is_empty() {
        return 0;
    }
    let index = code_index_key(ctx, &normalized);
    let members: Vec<String> = redis::cmd("SMEMBERS")
        .arg(&index)
        .query_async(&mut conn)
        .await
        .unwrap_or_default();
    let mut removed = 0;
    for member in &members {
        let Ok(user_id) = member.parse::<i64>() else {
            continue;
        };
        let _: redis::RedisResult<()> = redis::cmd("DEL")
            .arg(user_key(ctx, user_id))
            .query_async(&mut conn)
            .await;
        let _: redis::RedisResult<()> = redis::cmd("SREM")
            .arg(all_users_key(ctx))
            .arg(member)
            .query_async(&mut conn)
            .await;
        removed += 1;
    }
    let _: redis::RedisResult<()> = redis::cmd("DEL").arg(&index).query_async(&mut conn).await;
    removed
}

pub async fn get_sticky_discount(ctx: &Ctx, user_id: i64) -> Option<StickyDiscount> {
    let data = read_payload(ctx, user_id).await?;
    let code = data.code.to_uppercase();
    let discount = match discount_codes::validate_discount_code(&ctx.app.db, &code, Some(user_id)).await {
        Ok(discount) => discount,
        Err(_) => {
            clear_sticky_discount(ctx, user_id, Some(&code)).await;
            return None;
        }
    };
    if discount.expiration_date.unwrap_or(0) == 0 {
        clear_sticky_discount(ctx, user_id, Some(&code)).await;
        return None;
    }
    let set_at = if data.set_at == 0 { now_secs() } else { data.set_at };
    let sticky = sticky_from_discount(&discount, set_at);
    if let Some(mut conn) = connection(ctx).await {
        let _ = write_payload(ctx, &mut conn, user_id, &sticky).await;
    }
    Some(sticky)
}

pub async fn apply_sticky_discount(ctx: &Ctx, user_id: i64, code: &str) -> (bool, String) {
    let normalized = code.trim().to_uppercase();
    if normalized.is_empty() {
        return (false, fa("reseller_account.bad_discount").to_string());
    }
    let discount = match discount_codes::validate_discount_code(&ctx.app.db, &normalized, Some(user_id)).await
    {
        Ok(discount) => discount,
        Err(message) => return (false, message.to_string()),
    };
    if discount.expiration_date.unwrap_or(0) == 0 {
        return (false, fa("sticky_discount.not_temporary").to_string());
    }
    let existing = get_sticky_discount(ctx, user_id).await;
    if existing.as_ref().is_some_and(|e| e.code == normalized) {
        return (true, "already_applied".to_string());
    }
    let Some(mut conn) = connection(ctx).await else {
        return (false, "Redis unavailable".to_string());
    };
    let payload = sticky_from_discount(&discount, now_secs());
    if let Some(previous) = existing.as_ref().filter(|e| e.code != payload.code) {
        remove_user_from_indexes(ctx, &mut conn, user_id, Some(&previous.code)).await;
    }
    if let Err(err) = write_payload(ctx, &mut conn, user_id, &payload).await {
        tracing::warn!("apply_sticky_discount({user_id}): {err:#}");
        return (false, "Redis unavailable".to_string());
    }
    let _: redis::RedisResult<()> = redis::cmd("SADD")
        .arg(all_users_key(ctx))
        .arg(user_id.to_string())
        .query_async(&mut conn)
        .await;
    let _: redis::RedisResult<()> = redis::cmd("SADD")
        .arg(code_index_key(ctx, &payload.code))
        .arg(user_id.to_string())
        .query_async(&mut conn)
        .await;
    (true, "applied".to_string())
}

pub fn build_discount_deep_link(bot_username: &str, code: &str) -> String {
    let username = {
        let trimmed = bot_username.trim_start_matches('@');
        if trimmed.is_empty() { "bot" } else { trimmed }
    };
    format!(
        "https://t.me/{username}?start={DISCOUNT_PREFIX}{}",
        code.to_uppercase()
    )
}

fn expiry_parts(expiration_date: i64) -> (String, String) {
    time_date(Some(DateInput::Timestamp(expiration_date as f64)))
        .map(|t| (t.jf, t.remaining_days))
        .unwrap_or_default()
}

pub fn format_sticky_applied_message(sticky: &StickyDiscount) -> String {
    let (expiry, remaining) = expiry_parts(sticky.expiration_date);
    let visibility = if sticky.is_public {
        fa("admin_discounts.public")
    } else {
        fa("admin_discounts.private")
    };
    let usage_line = if sticky.is_public {
        String::new()
    } else {
        fa_with(
            "sticky_discount.usage",
            &[("used", &sticky.times_used), ("limit", &sticky.usage_limit)],
        )
    };
    fa_with(
        "sticky_discount.applied",
        &[
            ("code", &sticky.code),
            ("percent", &sticky.discount_percentage),
            ("kind", &visibility),
            ("expiry", &expiry),
            ("remaining", &remaining),
            ("usage", &usage_line),
        ],
    )
}

pub fn format_profile_sticky_discount(sticky: &StickyDiscount, bot_username: &str) -> String {
    let (expiry, remaining) = expiry_parts(sticky.expiration_date);
    let link = build_discount_deep_link(bot_username, &sticky.code);
    fa_with(
        "sticky_discount.profile",
        &[
            ("code", &sticky.code),
            ("percent", &sticky.discount_percentage),
            ("expiry", &expiry),
            ("remaining", &remaining),
            ("link", &link),
        ],
    )
}

pub async fn count_sticky_assigned_users(ctx: &Ctx) -> i64 {
    let Some(mut conn) = connection(ctx).await else {
        return 0;
    };
    redis::cmd("SCARD")
        .arg(all_users_key(ctx))
        .query_async(&mut conn)
        .await
        .unwrap_or(0)
}

pub async fn count_sticky_users_for_code(ctx: &Ctx, code: &str) -> i64 {
    if code.is_empty() {
        return 0;
    }
    let Some(mut conn) = connection(ctx).await else {
        return 0;
    };
    redis::cmd("SCARD")
        .arg(code_index_key(ctx, code))
        .query_async(&mut conn)
        .await
        .unwrap_or(0)
}

pub fn format_discount_deep_links_text(bot_username: &str, code: &str) -> String {
    let link = build_discount_deep_link(bot_username, code);
    fa_with("sticky_discount.deep_link", &[("link", &link)])
}

pub async fn get_sticky_assignment_stats(ctx: &Ctx) -> Vec<(String, i64)> {
    let Some(mut conn) = connection(ctx).await else {
        return Vec::new();
    };
    let pattern = ctx.app.redis.key("sticky_discount:code:*");
    let mut keys: Vec<String> = Vec::new();
    let mut cursor: u64 = 0;
    loop {
        let page: redis::RedisResult<(u64, Vec<String>)> = redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(&pattern)
            .arg("COUNT")
            .arg(200)
            .query_async(&mut conn)
            .await;
        match page {
            Ok((next, batch)) => {
                keys.extend(batch);
                if next == 0 {
                    break;
                }
                cursor = next;
            }
            Err(err) => {
                tracing::warn!("get_sticky_assignment_stats: {err}");
                break;
            }
        }
    }
    let mut stats: Vec<(String, i64)> = Vec::new();
    for key in keys {
        let code = key.rsplit(':').next().unwrap_or_default().to_string();
        let count: i64 = redis::cmd("SCARD")
            .arg(&key)
            .query_async(&mut conn)
            .await
            .unwrap_or(0);
        match stats.iter_mut().find(|(existing, _)| *existing == code) {
            Some(entry) => entry.1 = count,
            None => stats.push((code, count)),
        }
    }
    stats
}
