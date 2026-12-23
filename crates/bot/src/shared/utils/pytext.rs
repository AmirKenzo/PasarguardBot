use pgb_telegram::format::pystr::{decimal_value, py_int_str};
use serde_json::Value;

fn digit_value(ch: char) -> Option<u32> {
    pgb_domain::format::ascii_digit(ch).to_digit(10)
}

pub fn py_isdigit(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|ch| digit_value(ch).is_some())
}

pub fn is_decimal(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|ch| decimal_value(u32::from(ch)).is_some())
}

pub fn decimal_to_i64(text: &str) -> Option<i64> {
    if is_decimal(text) { py_int_str(text) } else { None }
}

pub fn digits_to_i64(text: &str) -> Option<i64> {
    if !py_isdigit(text) {
        return None;
    }
    let ascii: String = text
        .chars()
        .filter_map(digit_value)
        .filter_map(|digit| char::from_digit(digit, 10))
        .collect();
    ascii.parse().ok()
}

pub fn py_int_text(text: &str) -> Option<i64> {
    let trimmed = pgb_domain::pyfmt::py_strip(text).replace('_', "");
    let (sign, body) = match trimmed.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, trimmed.strip_prefix('+').unwrap_or(&trimmed)),
    };
    digits_to_i64(body).map(|value| sign * value)
}

pub fn state_value_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

pub fn percent_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}
