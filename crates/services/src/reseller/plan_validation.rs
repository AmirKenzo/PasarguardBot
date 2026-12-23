use pgb_core::i18n::fa;
use serde_json::{Map, Value};

use super::plan_rules::{
    ADDON_DAYS, ADDON_USERS, ADDON_VOLUME, FIXED, HOURLY, PER_GB, PER_TB, UNLIMITED, USAGE, rule_for,
};

pub use super::plan_rules::Need;

pub const ALL_MODES: [&str; 6] = [FIXED, UNLIMITED, USAGE, HOURLY, PER_GB, PER_TB];
pub const CREATABLE_MODES: [&str; 4] = [FIXED, UNLIMITED, USAGE, HOURLY];
pub const PREPAID_MODES: [&str; 2] = [FIXED, UNLIMITED];
pub const LIVE_RATE_MODES: [&str; 2] = [HOURLY, USAGE];

pub const ADDON_PRICE_FIELDS: [(&str, &str); 3] = [
    (ADDON_DAYS, "addon_day_price"),
    (ADDON_VOLUME, "addon_gb_price"),
    (ADDON_USERS, "addon_user_price"),
];

fn number(values: &Map<String, Value>, key: &str) -> f64 {
    match values.get(key) {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0),
        Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
        Some(Value::String(text)) => text.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn int(values: &Map<String, Value>, key: &str) -> i64 {
    number(values, key).trunc() as i64
}

pub fn validate_plan(values: &Map<String, Value>, existing_mode: Option<&str>) -> Option<String> {
    let mode = values.get("pricing_mode").and_then(Value::as_str).unwrap_or("");
    if !ALL_MODES.contains(&mode) {
        return Some(fa("reseller_plan_rules.bad_mode").into());
    }
    if !CREATABLE_MODES.contains(&mode) && Some(mode) != existing_mode {
        return Some(fa("admin_reseller_plans.mode_not_creatable").into());
    }
    let spec = rule_for(Some(mode));
    if number(values, spec.price_field) <= 0.0 {
        return Some(
            match mode {
                FIXED => fa("reseller_plan_rules.fixed_price"),
                UNLIMITED => fa("reseller_plan_rules.unlimited_price"),
                USAGE => fa("reseller_plan_rules.usage_price"),
                HOURLY => fa("reseller_plan_rules.hourly_price"),
                _ => fa("reseller_plan_rules.unit_price"),
            }
            .into(),
        );
    }
    if spec.volume == Need::Required && int(values, "data_limit") <= 0 {
        return Some(fa("reseller_plan_rules.fixed_volume").into());
    }
    if spec.duration == Need::Required && int(values, "duration") <= 0 {
        return Some(fa("reseller_plan_rules.duration").into());
    }
    if int(values, "data_limit") < 0 || int(values, "max_users") < 0 {
        return Some(fa("reseller_plan_rules.negative_value").into());
    }
    if ADDON_PRICE_FIELDS
        .iter()
        .any(|(_, field)| number(values, field) < 0.0)
    {
        return Some(fa("reseller_plan_rules.negative_addon_price").into());
    }
    if mode == PER_GB || mode == PER_TB {
        let max_volume = number(values, "max_volume");
        if max_volume != 0.0 && max_volume < number(values, "min_volume") {
            return Some(fa("reseller_plan_rules.volume_range").into());
        }
    }
    None
}

pub fn normalize_plan(values: &Map<String, Value>) -> Map<String, Value> {
    let mode = values.get("pricing_mode").and_then(Value::as_str).unwrap_or("");
    let spec = rule_for(Some(mode));
    let mut out = values.clone();
    if spec.volume == Need::None {
        out.insert("data_limit".into(), Value::from(0));
    }
    if spec.duration == Need::None {
        out.insert("duration".into(), Value::from(0));
    }
    if spec.price_field == "unit_price" {
        out.insert("price".into(), Value::from(0));
    } else if PREPAID_MODES.contains(&spec.mode) {
        out.insert("unit_price".into(), Value::from(0));
    }
    for (addon, field) in ADDON_PRICE_FIELDS {
        if !spec.addons.contains(&addon) {
            out.insert(field.into(), Value::from(0));
        }
    }
    out
}
