use pgb_core::i18n::tr;
use pgb_domain::models::Panels;
use pgb_domain::pyfmt::fmt_g;
use serde_json::Value;

use crate::payments::support::{parse_py_float, py_int};

pub const CUSTOM_PLAN_ID: &str = "custom";
const FEATURE_CUSTOM_BUY: &str = "custom_buy";

#[derive(Clone, Copy, Debug)]
pub struct CustomBuySettings {
    pub enabled: bool,
    pub price_per_gb: i64,
    pub price_per_day: i64,
    pub min_gb: f64,
    pub max_gb: f64,
    pub min_days: i64,
    pub max_days: i64,
    pub ip_limit: i64,
}

impl Default for CustomBuySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            price_per_gb: 0,
            price_per_day: 0,
            min_gb: 1.0,
            max_gb: 1000.0,
            min_days: 1,
            max_days: 365,
            ip_limit: 0,
        }
    }
}

impl CustomBuySettings {
    pub fn is_ready(&self) -> bool {
        self.enabled
            && self.price_per_gb > 0
            && self.price_per_day > 0
            && self.min_gb > 0.0
            && self.max_gb >= self.min_gb
            && self.min_days > 0
            && self.max_days >= self.min_days
    }

    pub fn price(&self, storage_gb: f64, duration_days: i64) -> i64 {
        let total = storage_gb * self.price_per_gb as f64 + (duration_days * self.price_per_day) as f64;
        total.round_ties_even() as i64
    }
}

fn number_of(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        Value::String(text) => parse_py_float(text),
        _ => None,
    }
}

fn non_negative_int(value: Option<&Value>, default: i64) -> i64 {
    value
        .and_then(py_int)
        .filter(|number| *number >= 0)
        .unwrap_or(default)
}

fn positive_number(value: Option<&Value>, default: f64) -> f64 {
    value
        .and_then(number_of)
        .filter(|number| *number > 0.0)
        .unwrap_or(default)
}

pub fn panel_custom_buy_settings(panel: &Panels) -> CustomBuySettings {
    let raw = match &panel.feature_settings {
        Value::Object(feature) => match feature.get(FEATURE_CUSTOM_BUY) {
            Some(Value::Object(raw)) => raw,
            _ => return CustomBuySettings::default(),
        },
        _ => return CustomBuySettings::default(),
    };
    let defaults = CustomBuySettings::default();
    CustomBuySettings {
        enabled: raw.get("enabled").is_some_and(crate::payments::support::truthy),
        price_per_gb: non_negative_int(raw.get("price_per_gb"), defaults.price_per_gb),
        price_per_day: non_negative_int(raw.get("price_per_day"), defaults.price_per_day),
        min_gb: positive_number(raw.get("min_gb"), defaults.min_gb),
        max_gb: positive_number(raw.get("max_gb"), defaults.max_gb),
        min_days: non_negative_int(raw.get("min_days"), defaults.min_days).max(1),
        max_days: non_negative_int(raw.get("max_days"), defaults.max_days).max(1),
        ip_limit: non_negative_int(raw.get("ip_limit"), defaults.ip_limit),
    }
}

pub fn panel_custom_buy_enabled(panel: &Panels) -> bool {
    panel_custom_buy_settings(panel).is_ready()
}

pub fn format_gb_value(value: f64) -> String {
    if value == value.trunc() {
        (value as i64).to_string()
    } else {
        fmt_g(value)
    }
}

pub fn validate_custom_gb(settings: &CustomBuySettings, raw: &str) -> Result<f64, String> {
    let text = raw.trim().replace(',', ".");
    let Some(value) = parse_py_float(&text) else {
        return Err(tr("custom_buy.volume_not_a_number", &[]));
    };
    if value.is_nan() || value <= 0.0 {
        return Err(tr("custom_buy.volume_not_positive", &[]));
    }
    if value < settings.min_gb || value > settings.max_gb {
        return Err(tr(
            "custom_buy.volume_out_of_range",
            &[
                ("min", &format_gb_value(settings.min_gb)),
                ("max", &format_gb_value(settings.max_gb)),
            ],
        ));
    }
    Ok(value)
}

pub fn validate_custom_days(settings: &CustomBuySettings, raw: &str) -> Result<i64, String> {
    let text = raw.trim().replace(',', "");
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
        return Err(tr("custom_buy.days_not_a_number", &[]));
    }
    match text.parse::<i64>() {
        Ok(value) if value >= settings.min_days && value <= settings.max_days => Ok(value),
        _ => Err(tr(
            "custom_buy.days_out_of_range",
            &[("min", &settings.min_days), ("max", &settings.max_days)],
        )),
    }
}
