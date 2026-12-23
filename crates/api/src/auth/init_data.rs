use hmac::{Hmac, Mac};
use indexmap::IndexMap;
use pgb_core::i18n::fa;
use sha2::Sha256;

use super::{compare_digest_str, now};

pub const INIT_DATA_MAX_AGE_SECONDS: i64 = 24 * 60 * 60;
const INIT_DATA_FUTURE_SKEW_SECONDS: i64 = 60;

pub fn parse_init_data(text: &str) -> IndexMap<String, String> {
    let mut params = IndexMap::new();
    for (key, value) in parse_qsl(text, false) {
        params.insert(key, value);
    }
    params
}

pub fn parse_qsl(text: &str, keep_blank_values: bool) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for field in text.split('&') {
        if field.is_empty() {
            continue;
        }
        let (name, value) = match field.split_once('=') {
            Some((name, value)) => (name, value),
            None if keep_blank_values => (field, ""),
            None => continue,
        };
        if value.is_empty() && !keep_blank_values {
            continue;
        }
        out.push((unquote_plus(name), unquote_plus(value)));
    }
    out
}

pub fn unquote_plus(text: &str) -> String {
    let replaced = text.replace('+', " ");
    percent_encoding::percent_decode_str(&replaced)
        .decode_utf8_lossy()
        .into_owned()
}

pub fn py_int(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    let (sign, rest) = match trimmed.as_bytes().first() {
        Some(b'-') => ("-", &trimmed[1..]),
        Some(b'+') => ("", &trimmed[1..]),
        _ => ("", trimmed),
    };
    if rest.is_empty() || rest.starts_with('_') || rest.ends_with('_') || rest.contains("__") {
        return None;
    }
    let digits: String = rest
        .chars()
        .filter(|ch| *ch != '_')
        .map(|ch| ch.to_digit(10).and_then(|d| char::from_digit(d, 10)))
        .collect::<Option<String>>()?;
    format!("{sign}{digits}").parse().ok()
}

pub fn validate_webapp_data(
    params: &IndexMap<String, String>,
    bot_token: &str,
) -> anyhow::Result<Result<(), &'static str>> {
    let Some(hash_received) = params.get("hash") else {
        return Ok(Err(fa("errors.init_data_missing_hash")));
    };
    let mut signed: Vec<(&String, &String)> =
        params.iter().filter(|(key, _)| key.as_str() != "hash").collect();
    signed.sort_by(|a, b| a.0.cmp(b.0));
    let data_check_string = signed
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("\n");

    let mut secret = <Hmac<Sha256> as Mac>::new_from_slice(b"WebAppData").expect("any key length");
    secret.update(bot_token.as_bytes());
    let secret_key = secret.finalize().into_bytes();
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&secret_key).expect("any key length");
    mac.update(data_check_string.as_bytes());
    let expected = hex::encode(mac.finalize().into_bytes());

    if !compare_digest_str(&expected, hash_received)? {
        return Ok(Err(fa("errors.init_data_bad_signature")));
    }

    let auth_date = params
        .get("auth_date")
        .filter(|value| !value.is_empty())
        .and_then(|value| py_int(value))
        .unwrap_or(0);
    let current = now() as i64;
    if auth_date <= 0 || auth_date > current + INIT_DATA_FUTURE_SKEW_SECONDS {
        return Ok(Err(fa("errors.init_data_bad_date")));
    }
    if current - auth_date > INIT_DATA_MAX_AGE_SECONDS {
        return Ok(Err(fa("errors.init_data_expired")));
    }
    Ok(Ok(()))
}
