use std::sync::Mutex;
use std::time::Duration;

use pgb_core::send_queue::Button;
use pgb_domain::models::Settings;
use pgb_domain::pyfmt::{float_repr, fmt_int_commas, json_dumps_unicode};
use pgb_telegram::{ParseMode, TextMessage, TgError};
use reqwest::header::{ACCEPT, CONNECTION, HeaderMap, HeaderValue, USER_AGENT};
use serde_json::Value;

use crate::Ctx;

pub mod log_type {
    pub const AUTO_CARD: &str = "auto_card";
    pub const CRYPTO: &str = "crypto";
    pub const STARS: &str = "stars";
    pub const OTHER: &str = "other";
    pub const PURCHASE: &str = "purchase";
    pub const REFERRAL: &str = "referral";
}

pub const NO_ACTION: &[u8] = b"no_action";

pub fn http_client(timeout: Duration) -> reqwest::Client {
    static CLIENTS: Mutex<Vec<(Duration, reqwest::Client)>> = Mutex::new(Vec::new());
    let mut clients = CLIENTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, client)) = clients.iter().find(|(known, _)| *known == timeout) {
        return client.clone();
    }
    let client = build_http_client(timeout);
    clients.push((timeout, client.clone()));
    client
}

fn build_http_client(timeout: Duration) -> reqwest::Client {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
    headers.insert(CONNECTION, HeaderValue::from_static("keep-alive"));
    headers.insert(USER_AGENT, HeaderValue::from_static(pgb_core::HTTP_USER_AGENT));
    reqwest::Client::builder()
        .default_headers(headers)
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default()
}

pub fn inline_row(text: impl Into<String>) -> Vec<Vec<Button>> {
    vec![vec![Button::callback(text, NO_ACTION)]]
}

pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

pub fn get<'a>(item: &'a Value, key: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    item.get(key).unwrap_or(&NULL)
}

pub fn first_truthy<'a>(item: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().map(|key| get(item, key)).find(|value| truthy(value))
}

pub fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(number) => match (number.as_i64(), number.as_u64()) {
            (Some(int), _) => int.to_string(),
            (None, Some(int)) => int.to_string(),
            _ => float_repr(number.as_f64().unwrap_or(0.0)),
        },
        Value::String(text) => text.clone(),
        other => json_dumps_unicode(other),
    }
}

pub fn py_int(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(flag) => Some(i64::from(*flag)),
        Value::Number(number) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .filter(|f| f.is_finite())
                .map(|f| f.trunc() as i64)
        }),
        Value::String(text) => parse_py_int(text),
        _ => None,
    }
}

pub fn parse_py_int(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
        || !digits.chars().all(|c| c.is_ascii_digit() || c == '_')
    {
        return None;
    }
    trimmed.replace('_', "").parse().ok()
}

pub fn parse_py_float(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    if trimmed.contains("__") || trimmed.starts_with('_') || trimmed.ends_with('_') {
        return None;
    }
    let cleaned = trimmed.replace('_', "");
    let lower = cleaned.to_ascii_lowercase();
    let body = lower.trim_start_matches(['+', '-']);
    if matches!(body, "inf" | "infinity" | "nan") {
        return cleaned.parse().ok();
    }
    if body.is_empty() || !body.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    cleaned.parse().ok()
}

pub fn py_commas(value: &Value) -> String {
    match value {
        Value::Number(number) => match number.as_i64() {
            Some(int) => fmt_int_commas(int),
            None => float_commas(number.as_f64().unwrap_or(0.0)),
        },
        Value::Bool(flag) => i64::from(*flag).to_string(),
        other => py_str(other),
    }
}

fn float_commas(value: f64) -> String {
    let repr = float_repr(value);
    if !value.is_finite() || repr.contains('e') {
        return repr;
    }
    let (sign, body) = match repr.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", repr.as_str()),
    };
    let (int_part, frac) = body.split_once('.').unwrap_or((body, "0"));
    let int_value: i64 = int_part.parse().unwrap_or(0);
    format!("{sign}{}.{frac}", fmt_int_commas(int_value))
}

pub fn setting(settings: &Settings, key: &str) -> Value {
    settings.get(key).unwrap_or(Value::Null)
}

pub fn setting_f64(settings: &Settings, key: &str) -> f64 {
    settings.get_f64(key).unwrap_or(0.0)
}

pub fn calculate_payment_bonus(amount: i64, bonus_enabled: bool, bonus_percent: f64) -> i64 {
    if !bonus_enabled || bonus_percent <= 0.0 {
        return 0;
    }
    (amount as f64 * bonus_percent / 100.0).trunc() as i64
}

pub async fn send_text(
    ctx: &Ctx,
    chat: i64,
    text: &str,
    mode: ParseMode,
    rows: Option<Vec<Vec<Button>>>,
) -> anyhow::Result<()> {
    let mut message = TextMessage::new(text, mode);
    if let Some(rows) = rows {
        message.buttons = pgb_telegram::buttons::from_buttons(&rows)?;
    }
    ctx.tg.send_message(chat, &message).await?;
    Ok(())
}

pub async fn delete_message(ctx: &Ctx, chat: i64, message_id: i64) {
    let Ok(id) = i32::try_from(message_id) else {
        return;
    };
    let _ = ctx.tg.delete_messages(chat, &[id], true).await;
}

pub fn is_user_unreachable(err: &anyhow::Error) -> Option<&'static str> {
    match err.downcast_ref::<TgError>() {
        Some(TgError::UserIsBlocked) => Some("UserIsBlockedError"),
        Some(TgError::InputUserDeactivated) => Some("InputUserDeactivatedError"),
        _ => None,
    }
}

pub fn log_followup_failure(err: &anyhow::Error, message: &str) {
    match is_user_unreachable(err) {
        Some(kind) => tracing::info!("{message} (user unreachable: {kind})"),
        None => tracing::error!("{message}: {err:#}"),
    }
}
