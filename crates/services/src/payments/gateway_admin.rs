use pgb_core::i18n::fa;
use pgb_domain::models::Settings;

use super::support::{py_str, truthy};
use super::tonpays::{MODE_CUSTOM, MODE_STANDARD, TonPaysClient, api_key_for};

const MASK: &str = "****";

pub fn mask_secret(value: Option<&str>) -> String {
    let value = value.unwrap_or("").trim();
    if value.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = value.chars().collect();
    if chars.len() > 10 {
        let head: String = chars[..4].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}{MASK}{tail}")
    } else {
        MASK.to_string()
    }
}

pub fn url_parts(url: &str) -> (String, String) {
    let (scheme, rest) = match url.split_once(':') {
        Some((scheme, rest))
            if scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) =>
        {
            (scheme.to_ascii_lowercase(), rest)
        }
        _ => (String::new(), url),
    };
    let netloc = rest
        .strip_prefix("//")
        .map(|tail| tail.split(['/', '?', '#']).next().unwrap_or_default().to_string())
        .unwrap_or_default();
    (scheme, netloc)
}

pub fn sms_webhook_url(webapp_url: &str) -> Option<String> {
    let webapp = webapp_url.trim().trim_end_matches('/');
    let (scheme, netloc) = url_parts(webapp);
    if !matches!(scheme.as_str(), "http" | "https") || netloc.is_empty() {
        return None;
    }
    if let Some(base) = webapp.strip_suffix("/webapp") {
        return Some(format!("{base}/sms"));
    }
    Some(format!("{scheme}://{netloc}/api/sms"))
}

pub fn tonpays_mode(settings: Option<&Settings>) -> &'static str {
    let mode = settings
        .and_then(|settings| settings.get("tonpays_mode"))
        .filter(truthy)
        .map_or_else(|| MODE_STANDARD.to_string(), |value| py_str(&value));
    if mode == MODE_CUSTOM {
        MODE_CUSTOM
    } else {
        MODE_STANDARD
    }
}

pub fn tonpays_api_key(settings: Option<&Settings>, mode: &str) -> String {
    settings.map_or_else(String::new, |settings| api_key_for(settings, mode))
}

pub fn tonpays_callback_url(webapp_url: &str) -> Option<String> {
    let (scheme, netloc) = url_parts(webapp_url);
    if scheme != "https" || netloc.is_empty() {
        return None;
    }
    Some(format!("https://{netloc}/api/payments/tonpays/callback"))
}

pub async fn tonpays_test_connection(api_key: &str, mode: &str) -> (bool, String) {
    match TonPaysClient::new(api_key.trim().to_string(), mode)
        .check("TP-CONNECTIONTEST")
        .await
    {
        Ok(_) => (true, fa("payment_gateways.connected").to_string()),
        Err(err) if matches!(err.code.as_deref(), Some("INVOICE_NOT_FOUND" | "ACCESS_DENIED")) => {
            (true, fa("payment_gateways.connected_key_valid").to_string())
        }
        Err(err) => (false, err.message),
    }
}
