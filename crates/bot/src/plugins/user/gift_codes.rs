use crate::keyboards::registry::static_text;
use pgb_core::i18n::tr;
use pgb_core::time::now_secs;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::user::add_money;
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_services::Ctx;
use pgb_services::LogText;
use pgb_services::payments::support::log_type;
use rand::seq::IndexedRandom;
use redis::aio::ConnectionManager;

use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation};
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::PluginContext;
use crate::plugins::admin::admin_home::get_bot_username;

pub const MODULE_NAME: &str = "user.gift_codes";
pub const MODULE_DESCRIPTION: &str = "Temporary wallet gift codes stored in Redis";

const MAX_TTL_HOURS: i64 = 24;
const MAX_USES: i64 = 100_000;
const GENERATED_CODE_LEN: usize = 10;
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const ATTEMPT_LIMIT: i64 = 5;
const GIFT_START_PREFIX: &str = "gift_";
const ATTEMPT_WINDOW_SECS: i64 = 60;

// Returns {0} missing/expired, {1} already used, {2} no uses left, {3, amount} claimed.
const REDEEM_SCRIPT: &str = r"
if redis.call('EXISTS', KEYS[1]) == 0 then return {0} end
if redis.call('SISMEMBER', KEYS[2], ARGV[1]) == 1 then return {1} end
local max_uses = tonumber(redis.call('HGET', KEYS[1], 'max_uses'))
if redis.call('SCARD', KEYS[2]) >= max_uses then return {2} end
redis.call('SADD', KEYS[2], ARGV[1])
local ttl = redis.call('PTTL', KEYS[1])
if ttl > 0 then redis.call('PEXPIRE', KEYS[2], ttl) end
return {3, tonumber(redis.call('HGET', KEYS[1], 'amount'))}
";

#[derive(Debug, PartialEq, Eq)]
enum RedeemOutcome {
    Missing,
    AlreadyUsed,
    Exhausted,
    Claimed(i64),
}

fn code_key(ctx: &Ctx, code: &str) -> String {
    ctx.app.redis.key(&format!("gift:code:{code}"))
}

fn used_key(ctx: &Ctx, code: &str) -> String {
    ctx.app.redis.key(&format!("gift:used:{code}"))
}

fn index_key(ctx: &Ctx) -> String {
    ctx.app.redis.key("gift:index")
}

fn attempts_key(ctx: &Ctx, user_id: i64) -> String {
    ctx.app.redis.key(&format!("gift:attempts:{user_id}"))
}

/// Uppercases a code and accepts only `[A-Z0-9_-]{4,32}`, so it is safe inside a Redis key.
fn normalize_code(raw: &str) -> Option<String> {
    let code = raw.trim().to_uppercase();
    let valid = (4..=32).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-');
    valid.then_some(code)
}

fn generate_code() -> String {
    let mut rng = rand::rng();
    (0..GENERATED_CODE_LEN)
        .filter_map(|_| CODE_ALPHABET.choose(&mut rng).map(|byte| char::from(*byte)))
        .collect()
}

fn command_args(event: &MessageEvent) -> Vec<String> {
    event
        .text()
        .split_whitespace()
        .skip(1)
        .map(str::to_string)
        .collect()
}

fn format_remaining(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (hours, minutes) = (seconds / 3_600, seconds % 3_600 / 60);
    if hours > 0 {
        tr(
            "gift_codes.hours_minutes",
            &[("hours", &hours), ("minutes", &minutes)],
        )
    } else {
        tr("gift_codes.minutes", &[("minutes", &minutes)])
    }
}

async fn redeem(
    conn: &mut ConnectionManager,
    ctx: &Ctx,
    code: &str,
    user_id: i64,
) -> redis::RedisResult<RedeemOutcome> {
    let result: Vec<i64> = redis::cmd("EVAL")
        .arg(REDEEM_SCRIPT)
        .arg(2)
        .arg(code_key(ctx, code))
        .arg(used_key(ctx, code))
        .arg(user_id)
        .query_async(conn)
        .await?;
    Ok(match result.as_slice() {
        [1] => RedeemOutcome::AlreadyUsed,
        [2] => RedeemOutcome::Exhausted,
        [3, amount] => RedeemOutcome::Claimed(*amount),
        _ => RedeemOutcome::Missing,
    })
}

async fn allow_attempt(conn: &mut ConnectionManager, ctx: &Ctx, user_id: i64) -> bool {
    let key = attempts_key(ctx, user_id);
    let count: redis::RedisResult<i64> = redis::cmd("INCR").arg(&key).query_async(conn).await;
    let Ok(count) = count else {
        return true;
    };
    if count == 1 {
        let _: redis::RedisResult<()> = redis::cmd("EXPIRE")
            .arg(&key)
            .arg(ATTEMPT_WINDOW_SECS)
            .query_async(conn)
            .await;
    }
    count <= ATTEMPT_LIMIT
}

pub async fn redeem_for_user(ctx: &Ctx, user_id: i64, code: &str) -> String {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return tr("gift_codes.unavailable", &[]);
    };
    if !allow_attempt(&mut conn, ctx, user_id).await {
        return tr("gift_codes.too_many_tries", &[]);
    }

    let amount = match redeem(&mut conn, ctx, code, user_id).await {
        Ok(RedeemOutcome::Claimed(amount)) => amount,
        Ok(RedeemOutcome::Missing) => {
            return tr("gift_codes.missing", &[]);
        }
        Ok(RedeemOutcome::AlreadyUsed) => {
            return tr("gift_codes.already_used", &[]);
        }
        Ok(RedeemOutcome::Exhausted) => return tr("gift_codes.used_up", &[]),
        Err(err) => {
            tracing::warn!("Gift code redeem failed for {user_id}: {err}");
            return tr("gift_codes.unavailable", &[]);
        }
    };

    let new_balance = match add_money(
        &ctx.app.db,
        user_id,
        amount,
        &Change::new(Reason::GiftCode).about("gift_code", code),
    )
    .await
    {
        Ok(Some(balance)) => balance,
        other => {
            if let Err(err) = other {
                tracing::warn!("Gift code credit failed for {user_id}: {err}");
            }
            let _: redis::RedisResult<()> = redis::cmd("SREM")
                .arg(used_key(ctx, code))
                .arg(user_id)
                .query_async(&mut conn)
                .await;
            return tr("gift_codes.credit_failed", &[]);
        }
    };

    ctx.enqueue_log_markdown(
        log_type::OTHER,
        LogText::t(
            "admin_logs.gift_redeemed",
            &[
                ("user_id", &user_id),
                ("code", &code),
                ("amount", &fmt_int_commas(amount)),
                ("balance", &fmt_int_commas(new_balance)),
            ],
        ),
    )
    .await;
    tr(
        "gift_codes.redeemed",
        &[
            ("amount", &fmt_int_commas(amount)),
            ("balance", &fmt_int_commas(new_balance)),
        ],
    )
}

async fn gift_link(ctx: &Ctx, code: &str) -> Option<String> {
    let username = get_bot_username(ctx).await;
    let username = username.trim().trim_start_matches('@');
    (!username.is_empty()).then(|| format!("https://t.me/{username}?start={GIFT_START_PREFIX}{code}"))
}

pub fn parse_gift_start_param(param: Option<&str>) -> Option<String> {
    let param = param?.trim();
    let prefix = param.get(..GIFT_START_PREFIX.len())?;
    if !prefix.eq_ignore_ascii_case(GIFT_START_PREFIX) {
        return None;
    }
    normalize_code(&param[GIFT_START_PREFIX.len()..])
}

async fn redeem_command(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let Some(code) = command_args(&event).first().and_then(|raw| normalize_code(raw)) else {
        event.reply(static_text("gift_codes.redeem_usage")).await?;
        return stop_propagation();
    };
    let text = redeem_for_user(event.ctx(), event.sender_id(), &code).await;
    event.reply(text).await?;
    stop_propagation()
}

struct NewGift {
    amount: i64,
    max_uses: i64,
    hours: i64,
    code: Option<String>,
}

fn parse_new_gift(args: &[String]) -> Result<NewGift, &'static str> {
    let [amount, max_uses, hours, rest @ ..] = args else {
        return Err(static_text("gift_codes.create_usage"));
    };
    let amount: i64 = amount
        .replace(',', "")
        .parse()
        .map_err(|_| static_text("gift_codes.invalid_amount"))?;
    let max_uses: i64 = max_uses
        .parse()
        .map_err(|_| static_text("gift_codes.invalid_uses"))?;
    let hours: i64 = hours
        .parse()
        .map_err(|_| static_text("gift_codes.invalid_hours"))?;
    if amount <= 0 {
        return Err(static_text("gift_codes.amount_not_positive"));
    }
    if !(1..=MAX_USES).contains(&max_uses) {
        return Err(static_text("gift_codes.uses_range"));
    }
    if !(1..=MAX_TTL_HOURS).contains(&hours) {
        return Err(static_text("gift_codes.hours_range"));
    }
    let code = match rest.first() {
        Some(raw) => Some(normalize_code(raw).ok_or(static_text("gift_codes.invalid_code"))?),
        None => None,
    };
    Ok(NewGift {
        amount,
        max_uses,
        hours,
        code,
    })
}

async fn create_gift(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let gift = match parse_new_gift(&command_args(&event)) {
        Ok(gift) => gift,
        Err(text) => {
            event.reply(text).await?;
            return stop_propagation();
        }
    };
    let Some(mut conn) = ctx.app.redis.get().await else {
        event.reply(static_text("gift_codes.unavailable")).await?;
        return stop_propagation();
    };

    let code = gift.code.unwrap_or_else(generate_code);
    let ttl = gift.hours * 3_600;
    let expires_at = now_secs() + ttl;
    let key = code_key(&ctx, &code);
    let created: redis::RedisResult<bool> = redis::cmd("HSETNX")
        .arg(&key)
        .arg("amount")
        .arg(gift.amount)
        .query_async(&mut conn)
        .await;
    match created {
        Ok(true) => {}
        Ok(false) => {
            event.reply(static_text("gift_codes.code_active")).await?;
            return stop_propagation();
        }
        Err(err) => {
            tracing::warn!("Gift code create failed: {err}");
            event.reply(static_text("gift_codes.unavailable")).await?;
            return stop_propagation();
        }
    }
    let stored: redis::RedisResult<()> = redis::pipe()
        .atomic()
        .cmd("HSET")
        .arg(&key)
        .arg("max_uses")
        .arg(gift.max_uses)
        .arg("expires_at")
        .arg(expires_at)
        .arg("created_by")
        .arg(event.sender_id())
        .ignore()
        .cmd("EXPIRE")
        .arg(&key)
        .arg(ttl)
        .ignore()
        .cmd("DEL")
        .arg(used_key(&ctx, &code))
        .ignore()
        .cmd("ZADD")
        .arg(index_key(&ctx))
        .arg(expires_at)
        .arg(&code)
        .ignore()
        .query_async(&mut conn)
        .await;
    if let Err(err) = stored {
        tracing::warn!("Gift code store failed: {err}");
        let _: redis::RedisResult<()> = redis::cmd("DEL").arg(&key).query_async(&mut conn).await;
        event.reply(static_text("gift_codes.unavailable")).await?;
        return stop_propagation();
    }

    let link_text = gift_link(&ctx, &code)
        .await
        .map(|link| tr("gift_codes.share_link", &[("link", &link)]))
        .unwrap_or_default();
    event
        .reply(tr(
            "gift_codes.created",
            &[
                ("code", &code),
                ("amount", &fmt_int_commas(gift.amount)),
                ("uses", &fmt_int_commas(gift.max_uses)),
                ("hours", &gift.hours),
                ("link", &link_text),
            ],
        ))
        .await?;
    stop_propagation()
}

async fn list_gifts(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let Some(mut conn) = ctx.app.redis.get().await else {
        event.reply(static_text("gift_codes.unavailable")).await?;
        return stop_propagation();
    };
    let now = now_secs();
    let index = index_key(&ctx);
    let _: redis::RedisResult<()> = redis::cmd("ZREMRANGEBYSCORE")
        .arg(&index)
        .arg("-inf")
        .arg(now)
        .query_async(&mut conn)
        .await;
    let codes: Vec<String> = redis::cmd("ZRANGE")
        .arg(&index)
        .arg(0)
        .arg(-1)
        .query_async(&mut conn)
        .await
        .unwrap_or_default();

    let mut lines = Vec::new();
    for code in codes {
        let fields: Vec<Option<i64>> = redis::cmd("HMGET")
            .arg(code_key(&ctx, &code))
            .arg("amount")
            .arg("max_uses")
            .arg("expires_at")
            .query_async(&mut conn)
            .await
            .unwrap_or_default();
        let [Some(amount), Some(max_uses), Some(expires_at)] = fields.as_slice() else {
            let _: redis::RedisResult<()> = redis::cmd("ZREM")
                .arg(&index)
                .arg(&code)
                .query_async(&mut conn)
                .await;
            continue;
        };
        let used: i64 = redis::cmd("SCARD")
            .arg(used_key(&ctx, &code))
            .query_async(&mut conn)
            .await
            .unwrap_or(0);
        let link = gift_link(&ctx, &code)
            .await
            .map(|link| format!("\n🔗 `{link}`"))
            .unwrap_or_default();
        lines.push(tr(
            "gift_codes.item",
            &[
                ("code", &code),
                ("amount", &fmt_int_commas(*amount)),
                ("used", &used),
                ("max_uses", &max_uses),
                ("remaining", &(format_remaining(expires_at - now))),
                ("link", &link),
            ],
        ));
    }

    let text = if lines.is_empty() {
        tr("gift_codes.none_active", &[])
    } else {
        tr("gift_codes.active", &[("list", &lines.join("\n\n"))])
    };
    event.reply(text).await?;
    stop_propagation()
}

async fn delete_gift(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx().clone();
    let Some(code) = command_args(&event).first().and_then(|raw| normalize_code(raw)) else {
        event.reply(static_text("gift_codes.delete_usage")).await?;
        return stop_propagation();
    };
    let Some(mut conn) = ctx.app.redis.get().await else {
        event.reply(static_text("gift_codes.unavailable")).await?;
        return stop_propagation();
    };
    let removed: redis::RedisResult<i64> = redis::cmd("DEL")
        .arg(code_key(&ctx, &code))
        .arg(used_key(&ctx, &code))
        .query_async(&mut conn)
        .await;
    let _: redis::RedisResult<()> = redis::cmd("ZREM")
        .arg(index_key(&ctx))
        .arg(&code)
        .query_async(&mut conn)
        .await;
    let text = match removed {
        Ok(count) if count > 0 => tr("gift_codes.deleted", &[("code", &code)]),
        Ok(_) => tr("gift_codes.not_found", &[]),
        Err(err) => {
            tracing::warn!("Gift code delete failed: {err}");
            tr("gift_codes.unavailable", &[])
        }
    };
    event.reply(text).await?;
    stop_propagation()
}

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = plugin.ctx().app.config.admin_ids.clone();
    plugin.on_message(
        MessageFilter::new().incoming().pattern(r"^/redeem(?:\s|$)"),
        bot_is_offline(redeem_command),
    )?;
    plugin.on_message(
        MessageFilter::new()
            .incoming()
            .pattern(r"^/gift(?:\s|$)")
            .from_users(admins.clone()),
        create_gift,
    )?;
    plugin.on_message(
        MessageFilter::new()
            .incoming()
            .pattern(r"^/gifts$")
            .from_users(admins.clone()),
        list_gifts,
    )?;
    plugin.on_message(
        MessageFilter::new()
            .incoming()
            .pattern(r"^/delgift(?:\s|$)")
            .from_users(admins),
        delete_gift,
    )?;
    Ok(())
}
