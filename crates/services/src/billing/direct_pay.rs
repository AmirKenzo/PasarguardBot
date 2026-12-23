use pgb_core::i18n::fa_with;
use pgb_core::time::now_secs;
use pgb_domain::language::user_language;
use pgb_domain::pyfmt::{fmt_int_commas, json_dumps_unicode};
use pgb_domain::repo::user as user_repo;
use pgb_domain::texts::{default_bot_text, get_bot_text};
use pgb_telegram::ParseMode;
use serde_json::{Map, Value};

use super::home_markup::send_with_home_keyboard;
use super::{reseller_purchase, vpn_purchase, vpn_renew};
use crate::Ctx;
use crate::payments::support::{py_int, send_text};

pub const STATUS_PENDING: &str = "pending";
pub const STATUS_LINKED: &str = "linked";
pub const STATUS_FULFILLING: &str = "fulfilling";
pub const STATUS_FULFILLED: &str = "fulfilled";
pub const STATUS_CANCELLED: &str = "cancelled";
pub const STATUS_FAILED: &str = "failed";

pub const KIND_VPN: &str = "vpn";
pub const KIND_RESELLER: &str = "reseller";
pub const KIND_RENEW: &str = "renew";

pub type Record = Map<String, Value>;

fn is_active(status: &str) -> bool {
    status == STATUS_PENDING || status == STATUS_LINKED
}

fn user_key(ctx: &Ctx, user_id: i64) -> String {
    ctx.app.redis.key(&format!("direct_pay:user:{user_id}"))
}

fn claim_key(ctx: &Ctx, user_id: i64) -> String {
    ctx.app.redis.key(&format!("direct_pay:user:{user_id}:claim"))
}

fn tx_key(ctx: &Ctx, transaction_id: i64) -> String {
    ctx.app.redis.key(&format!("direct_pay:tx:{transaction_id}"))
}

fn crypto_key(ctx: &Ctx, order_id: i64) -> String {
    ctx.app.redis.key(&format!("direct_pay:crypto:{order_id}"))
}

fn ttl_seconds(ctx: &Ctx) -> i64 {
    let configured = ctx.app.config.state_ttl_seconds;
    let configured = if configured == 0 { 86400 } else { configured };
    configured.max(86400)
}

fn claim_ttl_seconds(ctx: &Ctx) -> i64 {
    let configured = ctx.app.config.lock_ttl_seconds;
    let configured = if configured == 0 { 300 } else { configured };
    configured.max(60)
}

fn deserialize(raw: Option<String>) -> Option<Record> {
    let raw = raw.filter(|r| !r.is_empty())?;
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(map)) if map.get("user_id").is_some_and(|v| !v.is_null()) => Some(map),
        _ => None,
    }
}

fn status_of(record: &Record) -> String {
    match record.get("status") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => crate::payments::support::py_str(other),
    }
}

fn record_id(record: &Record, key: &str) -> Option<i64> {
    record.get(key).filter(|v| !v.is_null()).and_then(py_int)
}

type Conn = redis::aio::ConnectionManager;

async fn redis_get(conn: &mut Conn, key: &str) -> redis::RedisResult<Option<String>> {
    redis::cmd("GET").arg(key).query_async(conn).await
}

async fn redis_del(conn: &mut Conn, key: &str) -> redis::RedisResult<()> {
    redis::cmd("DEL").arg(key).query_async(conn).await
}

async fn clear_claim(ctx: &Ctx, user_id: i64) {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return;
    };
    if let Err(err) = redis_del(&mut conn, &claim_key(ctx, user_id)).await {
        tracing::warn!("direct_pay clear_claim({user_id}): {err}");
    }
}

pub async fn get_pending(ctx: &Ctx, user_id: i64) -> Option<Record> {
    let mut conn = ctx.app.redis.get().await?;
    match redis_get(&mut conn, &user_key(ctx, user_id)).await {
        Ok(raw) => deserialize(raw),
        Err(err) => {
            tracing::warn!("direct_pay get_pending({user_id}): {err}");
            None
        }
    }
}

async fn write(ctx: &Ctx, user_id: i64, record: &mut Record) -> anyhow::Result<()> {
    let mut conn = ctx
        .app
        .redis
        .get()
        .await
        .ok_or_else(|| anyhow::anyhow!("Redis unavailable"))?;
    record.insert("updated_at".into(), Value::from(now_secs()));
    redis::cmd("SET")
        .arg(user_key(ctx, user_id))
        .arg(json_dumps_unicode(&Value::Object(record.clone())))
        .arg("EX")
        .arg(ttl_seconds(ctx))
        .query_async::<()>(&mut conn)
        .await?;
    Ok(())
}

async fn drop_links(ctx: &Ctx, conn: &mut Conn, record: &Record) -> redis::RedisResult<()> {
    if let Some(tx_id) = record_id(record, "transaction_id") {
        redis_del(conn, &tx_key(ctx, tx_id)).await?;
    }
    if let Some(order_id) = record_id(record, "crypto_order_id") {
        redis_del(conn, &crypto_key(ctx, order_id)).await?;
    }
    Ok(())
}

pub async fn cancel_pending_for_user(ctx: &Ctx, user_id: i64) -> Option<Record> {
    let mut conn = ctx.app.redis.get().await?;
    let result = async {
        let Some(mut record) = get_pending(ctx, user_id).await else {
            clear_claim(ctx, user_id).await;
            return anyhow::Ok(None);
        };
        let status = status_of(&record);
        if !is_active(&status) && status != STATUS_FULFILLING {
            redis_del(&mut conn, &user_key(ctx, user_id)).await?;
            clear_claim(ctx, user_id).await;
            return Ok(Some(record));
        }
        record.insert("status".into(), Value::from(STATUS_CANCELLED));
        write(ctx, user_id, &mut record).await?;
        drop_links(ctx, &mut conn, &record).await?;
        redis_del(&mut conn, &user_key(ctx, user_id)).await?;
        clear_claim(ctx, user_id).await;
        Ok(Some(record))
    };
    match result.await {
        Ok(record) => record,
        Err(err) => {
            tracing::warn!("direct_pay cancel_pending_for_user({user_id}): {err}");
            None
        }
    }
}

pub async fn save_pending(
    ctx: &Ctx,
    user_id: i64,
    kind: &str,
    amount: i64,
    topup_amount: i64,
    payload: Value,
) -> anyhow::Result<()> {
    cancel_pending_for_user(ctx, user_id).await;
    let now = now_secs();
    let payload = if payload.is_null() {
        Value::Object(Map::new())
    } else {
        payload
    };
    let mut record = Record::new();
    record.insert("user_id".into(), Value::from(user_id));
    record.insert("kind".into(), Value::from(kind));
    record.insert("amount".into(), Value::from(amount));
    record.insert("topup_amount".into(), Value::from(topup_amount));
    record.insert("payload".into(), payload);
    record.insert("status".into(), Value::from(STATUS_PENDING));
    record.insert("transaction_id".into(), Value::Null);
    record.insert("crypto_order_id".into(), Value::Null);
    record.insert("created_at".into(), Value::from(now));
    write(ctx, user_id, &mut record).await
}

async fn link_pending(
    ctx: &Ctx,
    user_id: i64,
    field: &str,
    link_key: String,
    id: i64,
) -> anyhow::Result<Option<Record>> {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return Ok(None);
    };
    let Some(mut record) = get_pending(ctx, user_id).await else {
        return Ok(None);
    };
    if !is_active(&status_of(&record)) {
        return Ok(None);
    }
    record.insert(field.into(), Value::from(id));
    record.insert("status".into(), Value::from(STATUS_LINKED));
    write(ctx, user_id, &mut record).await?;
    redis::cmd("SET")
        .arg(link_key)
        .arg(json_dumps_unicode(&serde_json::json!({ "user_id": user_id })))
        .arg("EX")
        .arg(ttl_seconds(ctx))
        .query_async::<()>(&mut conn)
        .await?;
    Ok(Some(record))
}

pub async fn link_transaction(
    ctx: &Ctx,
    user_id: i64,
    transaction_id: i64,
) -> anyhow::Result<Option<Record>> {
    link_pending(
        ctx,
        user_id,
        "transaction_id",
        tx_key(ctx, transaction_id),
        transaction_id,
    )
    .await
}

pub async fn link_crypto_order(ctx: &Ctx, user_id: i64, order_id: i64) -> anyhow::Result<Option<Record>> {
    link_pending(
        ctx,
        user_id,
        "crypto_order_id",
        crypto_key(ctx, order_id),
        order_id,
    )
    .await
}

// Transaction, invoice and gateway ids overlap, so an id only counts with its own `field`.
fn is_paid_by(record: &Record, field: &str, id: i64) -> bool {
    record_id(record, field) == Some(id)
}

async fn claim_for_fulfillment(ctx: &Ctx, user_id: i64, field: &str, id: i64) -> Option<Record> {
    if !is_paid_by(&get_pending(ctx, user_id).await?, field, id) {
        return None;
    }
    let mut conn = ctx.app.redis.get().await?;
    let key = claim_key(ctx, user_id);
    let mut claimed = false;
    let result = async {
        let set: Option<String> = redis::cmd("SET")
            .arg(&key)
            .arg("1")
            .arg("NX")
            .arg("EX")
            .arg(claim_ttl_seconds(ctx))
            .query_async(&mut conn)
            .await?;
        claimed = set.is_some();
        if !claimed {
            return anyhow::Ok(None);
        }
        let Some(mut record) = deserialize(redis_get(&mut conn, &user_key(ctx, user_id)).await?) else {
            redis_del(&mut conn, &key).await?;
            return Ok(None);
        };
        if !is_active(&status_of(&record)) || !is_paid_by(&record, field, id) {
            redis_del(&mut conn, &key).await?;
            return Ok(None);
        }
        record.insert("status".into(), Value::from(STATUS_FULFILLING));
        write(ctx, user_id, &mut record).await?;
        Ok(Some(record))
    };
    match result.await {
        Ok(record) => record,
        Err(err) => {
            tracing::warn!("direct_pay claim_for_fulfillment({user_id}): {err}");
            if claimed && let Some(mut conn) = ctx.app.redis.get().await {
                let _ = redis_del(&mut conn, &key).await;
            }
            None
        }
    }
}

async fn finish(ctx: &Ctx, user_id: i64, status: &str) -> anyhow::Result<()> {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return Ok(());
    };
    let Some(mut record) = get_pending(ctx, user_id).await else {
        clear_claim(ctx, user_id).await;
        return Ok(());
    };
    record.insert("status".into(), Value::from(status));
    write(ctx, user_id, &mut record).await?;
    drop_links(ctx, &mut conn, &record).await?;
    redis_del(&mut conn, &user_key(ctx, user_id)).await?;
    clear_claim(ctx, user_id).await;
    Ok(())
}

pub async fn mark_fulfilled(ctx: &Ctx, user_id: i64) -> anyhow::Result<()> {
    finish(ctx, user_id, STATUS_FULFILLED).await
}

pub async fn mark_failed(ctx: &Ctx, user_id: i64) -> anyhow::Result<()> {
    finish(ctx, user_id, STATUS_FAILED).await
}

pub fn fill_placeholders(template: &str, parts: &[(&str, PlaceholderValue)]) -> String {
    let mut out = template.to_string();
    for (key, raw) in parts {
        let value = match raw {
            PlaceholderValue::Int(number) => fmt_int_commas(*number),
            PlaceholderValue::Text(text) => text.clone(),
        };
        out = out
            .replace(&format!("{{{key}:,}}"), &value)
            .replace(&format!("{{{key}}}"), &value);
    }
    out
}

pub enum PlaceholderValue {
    Int(i64),
    Text(String),
}

pub fn default_text(ctx: &Ctx, key: &str) -> String {
    default_bot_text(&ctx.app.i18n, key, None).unwrap_or_default()
}

pub async fn current_text(ctx: &Ctx, key: &str) -> String {
    get_bot_text(&ctx.app.db, key, &default_text(ctx, key), None).await
}

pub async fn bot_text(ctx: &Ctx, user_id: i64, key: &str) -> String {
    let lang = user_language(&ctx.app, user_id).await;
    get_bot_text(&ctx.app.db, key, &default_text(ctx, key), Some(lang)).await
}

pub async fn cancel_direct_pay_and_notify(ctx: &Ctx, user_id: i64) {
    if cancel_pending_for_user(ctx, user_id).await.is_none() {
        return;
    }
    let text = bot_text(ctx, user_id, "direct_pay_cancelled").await;
    if let Err(err) = send_text(ctx, user_id, &text, ParseMode::CustomMarkdown, None).await {
        tracing::warn!("notify_direct_pay_cancelled({user_id}): {err}");
    }
}

async fn notify_fulfill_failed(ctx: &Ctx, user_id: i64, renew: bool) -> anyhow::Result<()> {
    let balance = match user_repo::read_user(&ctx.app.db, user_id).await? {
        Some(user) => user.amount.unwrap_or(0),
        None => 0,
    };
    let key = if renew {
        "direct_pay_renew_fulfill_failed"
    } else {
        "direct_pay_fulfill_failed"
    };
    let template = bot_text(ctx, user_id, key).await;
    let text = fill_placeholders(&template, &[("balance", PlaceholderValue::Int(balance))]);
    if let Err(err) = send_text(ctx, user_id, &text, ParseMode::CustomMarkdown, None).await {
        tracing::warn!("direct_pay fulfill_failed notify({user_id}): {err}");
    }
    Ok(())
}

fn payload_value(payload: &Record, key: &str) -> Value {
    payload.get(key).cloned().unwrap_or(Value::Null)
}

fn payload_text(payload: &Record, key: &str) -> String {
    match payload.get(key) {
        Some(value) if crate::payments::support::truthy(value) => crate::payments::support::py_str(value),
        _ => String::new(),
    }
}

fn payload_discount(payload: &Record) -> Option<String> {
    Some(payload_text(payload, "discount_code")).filter(|code| !code.is_empty())
}

async fn fulfill_record(ctx: &Ctx, user_id: i64, record: Record) -> anyhow::Result<bool> {
    let kind = match record.get("kind") {
        Some(value) if crate::payments::support::truthy(value) => crate::payments::support::py_str(value),
        _ => String::new(),
    };
    let amount = match record.get("amount") {
        Some(value) if crate::payments::support::truthy(value) => {
            py_int(value).ok_or_else(|| anyhow::anyhow!("invalid direct-pay amount"))?
        }
        _ => 0,
    };
    let payload = match record.get("payload") {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    let is_renew = kind == KIND_RENEW;

    let user = user_repo::read_user(&ctx.app.db, user_id).await?;
    let sufficient = user.is_some_and(|user| user.amount.unwrap_or(0) >= amount);
    if !sufficient {
        mark_failed(ctx, user_id).await?;
        notify_fulfill_failed(ctx, user_id, is_renew).await?;
        return Ok(false);
    }

    let outcome: anyhow::Result<(bool, String)> = match kind.as_str() {
        KIND_VPN => {
            vpn_purchase::create_vpn_purchase_for_user(
                ctx,
                vpn_purchase::VpnPurchase {
                    user_id,
                    amount,
                    gig: payload_value(&payload, "gig"),
                    panel_code: payload_value(&payload, "panel"),
                    selected_plan_id: payload_value(&payload, "selected_plan_id"),
                    username: payload_text(&payload, "username"),
                    discount_code: payload_discount(&payload),
                    custom_days: payload_value(&payload, "custom_days"),
                    custom_ip_limit: payload_value(&payload, "custom_ip_limit"),
                    custom_price: payload_value(&payload, "custom_price"),
                },
            )
            .await
        }
        KIND_RESELLER => {
            reseller_purchase::create_reseller_purchase_for_user(
                ctx,
                reseller_purchase::ResellerPurchase {
                    user_id,
                    amount,
                    reseller_plan_id: payload_value(&payload, "reseller_plan_id"),
                    reseller_panel_code: payload_value(&payload, "reseller_panel_code"),
                    reseller_username: payload_text(&payload, "reseller_username"),
                    reseller_volume: payload_value(&payload, "reseller_volume"),
                    discount_code: payload_discount(&payload),
                },
            )
            .await
        }
        KIND_RENEW => {
            vpn_renew::create_vpn_renew_for_user(
                ctx,
                vpn_renew::VpnRenew {
                    user_id,
                    amount,
                    service_code: payload_value(&payload, "service_code"),
                    plan_id: payload_value(&payload, "selected_plan_id"),
                    panel_code: payload_value(&payload, "panel"),
                    discount_code: payload_discount(&payload),
                    config_name: payload_value(&payload, "config_name"),
                },
            )
            .await
        }
        _ => Ok((false, "unknown_kind".to_string())),
    };
    let raised = outcome.is_err();
    let (ok, err) = outcome.unwrap_or_else(|err| {
        tracing::error!("direct_pay fulfill error user={user_id}: {err:#}");
        (false, "exception".to_string())
    });

    let refusal = match kind.as_str() {
        KIND_VPN if err == "username_conflict" => Some(fa_with(
            "shop.username_taken",
            &[("username", &payload_text(&payload, "username"))],
        )),
        KIND_RESELLER if !ok && !raised => Some(err.clone()),
        _ => None,
    };
    if let Some(text) = refusal
        && let Err(err) = send_with_home_keyboard(ctx, user_id, &text).await
    {
        tracing::warn!("direct_pay refusal notify({user_id}): {err}");
    }
    if ok {
        mark_fulfilled(ctx, user_id).await?;
        return Ok(true);
    }
    tracing::warn!("direct_pay fulfill failed user={user_id} kind={kind} err={err}");
    mark_failed(ctx, user_id).await?;
    notify_fulfill_failed(ctx, user_id, is_renew).await?;
    Ok(false)
}

async fn try_fulfill(ctx: &Ctx, user_id: i64, field: &str, id: i64) -> anyhow::Result<bool> {
    let Some(record) = claim_for_fulfillment(ctx, user_id, field, id).await else {
        return Ok(false);
    };
    fulfill_record(ctx, user_id, record).await
}

pub async fn try_fulfill_after_manual_credit(
    ctx: &Ctx,
    transaction_id: i64,
    user_id: i64,
) -> anyhow::Result<bool> {
    try_fulfill(ctx, user_id, "transaction_id", transaction_id).await
}

pub async fn try_fulfill_after_crypto_credit(ctx: &Ctx, order_id: i64, user_id: i64) -> anyhow::Result<bool> {
    try_fulfill(ctx, user_id, "crypto_order_id", order_id).await
}

async fn cancel_linked(ctx: &Ctx, user_id: i64, field: &str, id: i64) {
    let linked = get_pending(ctx, user_id)
        .await
        .is_some_and(|record| is_paid_by(&record, field, id));
    if linked {
        cancel_direct_pay_and_notify(ctx, user_id).await;
    }
}

pub async fn cancel_after_manual_reject(ctx: &Ctx, transaction_id: i64, user_id: i64) {
    cancel_linked(ctx, user_id, "transaction_id", transaction_id).await;
}

pub async fn cancel_after_crypto_expire(ctx: &Ctx, order_id: i64, user_id: i64) {
    cancel_linked(ctx, user_id, "crypto_order_id", order_id).await;
}
