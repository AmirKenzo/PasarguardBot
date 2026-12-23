use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, Placeholder, fa, fa_with};
use std::sync::LazyLock;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use pgb_core::send_queue::{Outgoing, Target};
use pgb_domain::format::{DateInput, time_date};
use pgb_domain::models::enums::TransactionStatus;
use pgb_domain::models::{AutoCard, Settings};
use pgb_domain::pyfmt::{fmt_int_commas, py_slice, py_strip};
use pgb_domain::repo::auto_card::{self, AutoCardCredit};
use pgb_domain::repo::secrets::get_sms_webhook_secret;
use pgb_domain::repo::{settings as settings_repo, transactions};
use pgb_services::payments::auto_card_sms::{build_sms_envelope, extract_deposit_rial, normalize_sms_text};
use pgb_services::payments::support::{
    inline_row, log_followup_failure, log_type, py_str, send_text, truthy,
};
use pgb_services::{Ctx, LogText};
use pgb_telegram::ParseMode;
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::auth::compare_digest;
use crate::auth::init_data::parse_qsl;
use crate::error::{ApiError, HttpError};
use crate::json;
use crate::response::Reply;
use crate::routes::webhook::helpers::{html_escape, latin1_header};
use crate::routing::Router;
use crate::state::ApiState;

const SMS_SECRET_MIN_LENGTH: usize = 16;
const FAST_CONFIRM_SECONDS: i64 = 30;
const SLOW_CONFIRM_SECONDS: i64 = 600;
const DELIVERY_TTL_SECONDS: i64 = 7 * 24 * 3600;
const MESSAGE_ID_MAX_LENGTH: usize = 128;
const UNPARSED_LOG_MAX_CHARS: usize = 1000;
const DEPOSIT_HINTS: [&str; 4] = ["واریز", "انتقال به حساب شما", "دریافت وجه", "بستانکار"];

pub fn router() -> Router {
    Router::new().post("/sms", receive_sms_webhook)
}

fn extract_api_key(headers: &HeaderMap, body_key: Option<&str>) -> Option<String> {
    if let Some(key) = latin1_header(headers, "x-api-key").filter(|key| !key.is_empty()) {
        return Some(py_strip(&key).to_string());
    }
    if let Some(auth) = latin1_header(headers, "authorization").filter(|auth| !auth.is_empty()) {
        let auth = py_strip(&auth);
        if auth.to_lowercase().starts_with("bearer ") {
            let rest: String = auth.chars().skip(7).collect();
            return Some(py_strip(&rest).to_string());
        }
        return Some(auth.to_string());
    }
    body_key.map(|key| py_strip(key).to_string())
}

fn is_valid_api_key(api_key: Option<&str>) -> bool {
    let secret = get_sms_webhook_secret();
    let secret = py_strip(&secret);
    if secret.chars().count() < SMS_SECRET_MIN_LENGTH {
        tracing::warn!("SMS webhook rejected: sms_webhook_secret is not loaded or too short");
        return false;
    }
    match api_key.filter(|key| !key.is_empty()) {
        Some(key) => compare_digest(key.as_bytes(), secret.as_bytes()),
        None => false,
    }
}

fn delivery_id(headers: &HeaderMap, body_id: Option<&str>) -> Option<String> {
    static UNSAFE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[^A-Za-z0-9_.:-]").expect("valid pattern"));
    let raw = match body_id.filter(|id| !id.is_empty()) {
        Some(id) => id.to_string(),
        None => latin1_header(headers, "idempotency-key").filter(|id| !id.is_empty())?,
    };
    let cleaned = UNSAFE.replace_all(py_strip(&raw), "");
    let cleaned = py_slice(&cleaned, MESSAGE_ID_MAX_LENGTH);
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

fn delivery_key(ctx: &Ctx, message_id: &str) -> String {
    ctx.app.redis.key(&format!("sms:delivery:{message_id}"))
}

async fn claim_delivery(ctx: &Ctx, message_id: &str) -> bool {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return true;
    };
    let result: redis::RedisResult<Option<String>> = redis::cmd("SET")
        .arg(delivery_key(ctx, message_id))
        .arg("1")
        .arg("NX")
        .arg("EX")
        .arg(DELIVERY_TTL_SECONDS)
        .query_async(&mut conn)
        .await;
    match result {
        Ok(reply) => reply.is_some(),
        Err(err) => {
            tracing::warn!("SMS delivery marker unavailable: {err}");
            true
        }
    }
}

async fn release_delivery(ctx: &Ctx, message_id: &str) {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return;
    };
    let result: redis::RedisResult<i64> = redis::cmd("DEL")
        .arg(delivery_key(ctx, message_id))
        .query_async(&mut conn)
        .await;
    if let Err(err) = result {
        tracing::warn!("Releasing SMS delivery marker failed: {err}");
    }
}

async fn log_unparsed_sms(ctx: &Ctx, sms_text: &str, is_deposit: Option<bool>) {
    let text = normalize_sms_text(sms_text);
    if is_deposit != Some(true) && !DEPOSIT_HINTS.iter().any(|hint| text.contains(hint)) {
        return;
    }
    let snippet = if text.chars().count() <= UNPARSED_LOG_MAX_CHARS {
        text.clone()
    } else {
        format!("{}…", py_slice(&text, UNPARSED_LOG_MAX_CHARS))
    };
    let log = LogText::t("admin_logs.sms_unread", &[("sms", &html_escape(&snippet))]);
    ctx.enqueue_log_text(log_type::AUTO_CARD, log).await;
}

pub async fn process_payment_sms(
    ctx: &Ctx,
    sms_text: &str,
    fallback_amount_rial: Option<i64>,
    is_deposit: Option<bool>,
) -> anyhow::Result<()> {
    let amount = if let Some(parsed) = extract_deposit_rial(sms_text) {
        tracing::info!(
            "SMS deposit parsed bank_id={} amount_rial={}",
            parsed.bank_id,
            parsed.amount_rial
        );
        parsed.amount_rial
    } else if let Some(amount) = fallback_amount_rial.filter(|_| is_deposit != Some(false)) {
        tracing::info!("SMS deposit from forwarder amount (no bank rule matched) amount_rial={amount}");
        amount
    } else {
        tracing::info!("SMS ignored: no deposit amount matched");
        if is_deposit != Some(false) {
            log_unparsed_sms(ctx, sms_text, is_deposit).await;
        }
        return Ok(());
    };

    let db = &ctx.app.db;
    let settings = settings_repo::get_settings(db)
        .await
        .ok_or_else(|| anyhow::anyhow!("settings row is missing"))?;
    let bonus_enabled = settings.flag("auto_bonus_enabled");
    let bonus_percent = settings.get_i64("auto_bonus_percent").unwrap_or(0);
    let Some(credit) = auto_card::approve_and_credit(db, amount, bonus_enabled, bonus_percent).await? else {
        tracing::info!("SMS ignored: no pending auto-card invoice for amount_rial={amount}");
        return Ok(());
    };
    let shown_percent = if bonus_enabled { bonus_percent } else { 0 };
    report_payment(ctx, &settings, &credit, shown_percent).await;
    Ok(())
}

async fn report_payment(ctx: &Ctx, settings: &Settings, credit: &AutoCardCredit, shown_percent: i64) {
    let db = &ctx.app.db;
    let (record, bonus, new_balance) = (&credit.invoice, credit.bonus, credit.new_balance);
    // The money is in: a failure from here on is only logged.
    let log_failure = |step: &str, err: &dyn std::fmt::Display| {
        tracing::error!(
            "auto-card {step} failed after the credit user={} amount={} invoice={}: {err}",
            record.id,
            record.first_amount,
            record.code
        );
    };
    let stats = transaction_stats(ctx, record.id).await.unwrap_or_else(|err| {
        log_failure("transaction stats", &err);
        Stats::default()
    });
    if let Err(err) = notify_user(ctx, record, new_balance, bonus, shown_percent).await {
        log_followup_failure(&err, &format!("auto-card deposit {} notice failed", record.code));
    }
    log_payment(
        ctx,
        record,
        new_balance,
        &stats,
        bonus,
        shown_percent,
        settings.get("cart_num"),
        settings.get("cart_name"),
    )
    .await;
    if let Err(err) = auto_card::delete_by_amount(db, record.amount).await {
        log_failure("invoice removal", &err);
    }
}

fn format_duration(seconds: i64, lang: &str) -> String {
    let seconds = seconds.max(0);
    let (hours, minutes, secs) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    let part = |key: &str, count: i64| I18n::global().t(key, Some(lang), &[("count", &count)]);
    let mut parts = Vec::new();
    if hours != 0 {
        parts.push(part("format.hours", hours));
    }
    if minutes != 0 {
        parts.push(part("format.minutes", minutes));
    }
    if secs != 0 || parts.is_empty() {
        parts.push(part("format.seconds", secs));
    }
    parts.join(if lang == DEFAULT_LANGUAGE {
        fa("format.and")
    } else {
        " "
    })
}

fn speed_key(seconds: i64) -> Option<&'static str> {
    if seconds < FAST_CONFIRM_SECONDS {
        Some("admin_logs.approved_fast")
    } else if seconds > SLOW_CONFIRM_SECONDS {
        Some("admin_logs.approved_slow")
    } else {
        None
    }
}

fn mask_card(cart_num: Option<&Value>) -> String {
    let Some(value) = cart_num.filter(|value| !value.is_null()) else {
        return fa("format.unknown").into();
    };
    static NON_DIGIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\D").expect("valid pattern"));
    let digits = NON_DIGIT.replace_all(&py_str(value), "").into_owned();
    let chars: Vec<char> = digits.chars().collect();
    if chars.len() < 8 {
        return if digits.is_empty() {
            fa("format.unknown").into()
        } else {
            digits
        };
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}****{tail}")
}

#[derive(Default)]
struct Stats {
    manual_approved: i64,
    manual_rejected: i64,
    auto_approved: i64,
    auto_rejected: i64,
}

async fn transaction_stats(ctx: &Ctx, user_id: i64) -> anyhow::Result<Stats> {
    let db = &ctx.app.db;
    let count = |status: &'static str, method: &'static str| {
        transactions::count_user_transactions(db, user_id, Some(status), Some(method))
    };
    let (manual_approved, manual_rejected, auto_approved, auto_rejected) = tokio::try_join!(
        count(TransactionStatus::Approved.as_str(), "manual"),
        count(TransactionStatus::Rejected.as_str(), "manual"),
        count(TransactionStatus::Approved.as_str(), "auto"),
        count(TransactionStatus::Rejected.as_str(), "auto"),
    )?;
    Ok(Stats {
        manual_approved,
        manual_rejected,
        auto_approved,
        auto_rejected,
    })
}

fn balance_button(new_balance: i64) -> String {
    fa_with(
        "api_sms.new_balance_button",
        &[("balance", &fmt_int_commas(new_balance))],
    )
}

async fn notify_user(
    ctx: &Ctx,
    record: &AutoCard,
    new_balance: i64,
    bonus: i64,
    bonus_percent: i64,
) -> anyhow::Result<()> {
    let mut message = fa_with(
        "api_sms.approved_notice",
        &[
            ("code", &record.code),
            ("amount", &fmt_int_commas(record.first_amount)),
        ],
    );
    if bonus > 0 {
        message.push_str(&fa_with(
            "api_sms.approved_bonus",
            &[
                ("bonus", &fmt_int_commas(bonus)),
                ("bonus_percent", &bonus_percent),
                ("total", &fmt_int_commas(record.first_amount + bonus)),
            ],
        ));
    }
    send_text(
        ctx,
        record.id,
        &message,
        ParseMode::Html,
        Some(inline_row(balance_button(new_balance))),
    )
    .await?;
    Ok(())
}

async fn telegram_username(ctx: &Ctx, user_id: i64) -> Result<String, &'static str> {
    match ctx.tg.get_user(user_id).await {
        Ok(user) => user
            .username
            .filter(|name| !name.is_empty())
            .map(|name| format!("@{name}"))
            .ok_or("admin_logs.no_username"),
        Err(_) => Err("admin_logs.username_unknown"),
    }
}

fn jalali_label(timestamp: i64) -> String {
    time_date(Some(DateInput::Timestamp(timestamp as f64)))
        .map_or_else(|_| timestamp.to_string(), |date| date.jf)
}

#[allow(clippy::too_many_arguments)]
async fn log_payment(
    ctx: &Ctx,
    record: &AutoCard,
    new_balance: i64,
    stats: &Stats,
    bonus: i64,
    bonus_percent: i64,
    cart_num: Option<Value>,
    cart_name: Option<Value>,
) {
    let username = telegram_username(ctx, record.id).await;
    let credited = record.first_amount + bonus;
    let confirmed_ts = pgb_core::time::now_secs();
    let created_ts = if record.time != 0 {
        record.time
    } else {
        confirmed_ts
    };
    let duration_seconds = (confirmed_ts - created_ts).max(0);
    let card_label = mask_card(cart_num.as_ref());
    let card_owner = cart_name
        .as_ref()
        .filter(|name| truthy(name))
        .map(|name| py_strip(&py_str(name)).to_string());

    let text = |lang: &str| {
        let t = |key: &str, placeholders: &[Placeholder<'_>]| I18n::global().t(key, Some(lang), placeholders);
        let mut text = t(
            "admin_logs.auto_card_paid",
            &[
                ("code", &record.code),
                ("amount_rial", &fmt_int_commas(record.amount)),
                ("amount", &fmt_int_commas(record.first_amount)),
            ],
        );
        if bonus > 0 {
            text.push_str(&t(
                "admin_logs.auto_card_bonus",
                &[
                    ("bonus", &fmt_int_commas(bonus)),
                    ("percent", &bonus_percent),
                    ("total", &fmt_int_commas(credited)),
                ],
            ));
        }
        let card_owner = card_owner.clone().unwrap_or_else(|| t("format.unknown", &[]));
        let username = username.clone().unwrap_or_else(|key| t(key, &[]));
        let speed = speed_key(duration_seconds)
            .map(|key| t(key, &[]))
            .unwrap_or_default();
        text.push_str(&t(
            "admin_logs.auto_card_details",
            &[
                ("card", &card_label),
                ("card_owner", &card_owner),
                ("username", &username),
                ("user_id", &record.id),
                ("old_balance", &fmt_int_commas(new_balance - credited)),
                ("new_balance", &fmt_int_commas(new_balance)),
                ("created", &jalali_label(created_ts)),
                ("confirmed", &jalali_label(confirmed_ts)),
                ("duration", &format_duration(duration_seconds, lang)),
                ("speed", &speed),
                ("manual_approved", &fmt_int_commas(stats.manual_approved)),
                ("manual_rejected", &fmt_int_commas(stats.manual_rejected)),
                ("auto_approved", &fmt_int_commas(stats.auto_approved)),
                ("auto_rejected", &fmt_int_commas(stats.auto_rejected)),
            ],
        ));
        text + &format!(
            "#auto_card #payment_approved #invoice_{} #uid_{} #charge_{}{}",
            record.code,
            record.id,
            record.first_amount,
            if bonus > 0 { " #bonus" } else { "" }
        )
    };
    let log = ctx
        .render_log_text(LogText::new(text(DEFAULT_LANGUAGE), text("en")))
        .await;
    ctx.enqueue(
        Target::LogType(log_type::AUTO_CARD.to_string()),
        Outgoing::html(log).with_buttons(inline_row(balance_button(new_balance))),
    )
    .await;
}

fn grouped_form(text: &str) -> Map<String, Value> {
    let mut grouped: Map<String, Value> = Map::new();
    let mut lists: Vec<(String, Vec<String>)> = Vec::new();
    for (key, value) in parse_qsl(text, true) {
        match lists.iter_mut().find(|(name, _)| *name == key) {
            Some((_, values)) => values.push(value),
            None => lists.push((key, vec![value])),
        }
    }
    for (key, mut values) in lists {
        let value = if values.len() == 1 {
            Value::String(values.remove(0))
        } else {
            Value::Array(values.into_iter().map(Value::String).collect())
        };
        grouped.insert(key, value);
    }
    grouped
}

fn status(status: &str, reason: Option<&str>) -> Reply {
    match reason {
        Some(reason) => Reply::json(&json!({ "status": status, "reason": reason })),
        None => Reply::json(&json!({ "status": status })),
    }
}

async fn receive_sms_webhook(
    State(state): State<ApiState>,
    headers: HeaderMap,
    raw: Bytes,
) -> Result<Reply, ApiError> {
    let ctx = state.ctx();
    let content_type = latin1_header(&headers, "content-type")
        .unwrap_or_default()
        .to_lowercase();
    let mut json_body: Option<Map<String, Value>> = None;
    let mut form_body: Option<Map<String, Value>> = None;
    if content_type.contains("application/x-www-form-urlencoded") {
        form_body = Some(grouped_form(&String::from_utf8_lossy(&raw)));
    } else {
        let parsed = std::str::from_utf8(&raw)
            .ok()
            .and_then(|text| json::loads_str(text).ok());
        match parsed {
            Some(Value::Object(map)) => json_body = Some(map),
            Some(_) => {}
            None => {
                let text = String::from_utf8_lossy(&raw);
                if text.contains('=') {
                    form_body = Some(grouped_form(&text));
                }
            }
        }
    }

    let non_empty = |body: &Option<Map<String, Value>>| body.clone().filter(|map| !map.is_empty());
    let Some(envelope) = build_sms_envelope(non_empty(&json_body).as_ref(), non_empty(&form_body).as_ref())
    else {
        tracing::warn!("SMS webhook ignored: empty or invalid body");
        return Ok(status("ignored", Some("invalid_body")));
    };

    let api_key = extract_api_key(&headers, envelope.key.as_deref());
    if !is_valid_api_key(api_key.as_deref()) {
        tracing::warn!("Invalid SMS webhook key");
        return Err(HttpError::new(401, "Invalid API key").into());
    }
    if envelope.is_test {
        tracing::info!("SMS webhook test message received; nothing processed");
        return Ok(status("ignored", Some("test")));
    }

    let message_id = delivery_id(&headers, envelope.message_id.as_deref());
    if let Some(id) = &message_id
        && !claim_delivery(ctx, id).await
    {
        tracing::info!("SMS webhook duplicate delivery ignored id={id}");
        return Ok(status("ignored", Some("duplicate")));
    }

    match process_payment_sms(ctx, &envelope.text, envelope.amount_rial, envelope.is_deposit).await {
        Ok(()) => {
            tracing::info!("SMS payment processed successfully");
            Ok(status("success", None))
        }
        Err(err) => {
            tracing::error!("Failed to process SMS payment: {err:#}");
            if let Some(id) = &message_id {
                release_delivery(ctx, id).await;
            }
            Err(HttpError::new(500, "Failed to process SMS payment").into())
        }
    }
}
