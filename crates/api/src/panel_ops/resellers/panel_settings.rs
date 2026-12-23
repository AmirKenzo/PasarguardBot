use pgb_domain::db::json_truthy;
use pgb_domain::models::Panels;
use pgb_services::panels::feature_settings::feature_settings;
use serde_json::{Map, Value};

const FEATURE_SALES: &str = "sales";
const FEATURE_RESELLER_BUTTONS: &str = "reseller_buttons";
const FEATURE_RESELLER_CAPACITY: &str = "reseller_user_capacity";

const SALES_DEFAULTS: [(&str, bool); 2] = [("shop_enabled", true), ("reseller_enabled", true)];
pub const RESELLER_BUTTON_DEFAULTS: [(&str, bool); 9] = [
    ("credentials", true),
    ("change_password", true),
    ("toggle_status", true),
    ("usage_report", true),
    ("usage_cap", true),
    ("buy_user_capacity", true),
    ("extra_days", true),
    ("extra_volume", true),
    ("delete", true),
];
const CAPACITY_PRICE_DEFAULT: i64 = 2000;

fn flags_from(raw: Option<&Value>, defaults: &[(&str, bool)]) -> Map<String, Value> {
    let raw = raw.and_then(Value::as_object);
    defaults
        .iter()
        .map(|(key, default)| {
            let value = raw.and_then(|map| map.get(*key)).map_or(*default, json_truthy);
            (key.to_string(), Value::Bool(value))
        })
        .collect()
}

pub fn panel_reseller_sale_flag(panel: &Panels) -> bool {
    let feature = feature_settings(panel);
    panel.kind().supports_resellers()
        && flags_from(feature.get(FEATURE_SALES), &SALES_DEFAULTS)
            .get("reseller_enabled")
            .is_some_and(json_truthy)
}

pub fn panel_reseller_button_settings(panel: &Panels) -> Map<String, Value> {
    flags_from(
        feature_settings(panel).get(FEATURE_RESELLER_BUTTONS),
        &RESELLER_BUTTON_DEFAULTS,
    )
}

fn non_negative_int(value: Option<&Value>, default: i64) -> i64 {
    let parsed = match value {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|float| float.trunc() as i64)),
        Some(Value::Bool(flag)) => Some(i64::from(*flag)),
        Some(Value::String(text)) => text.trim().parse().ok(),
        _ => None,
    };
    parsed.filter(|number| *number >= 0).unwrap_or(default)
}

pub fn panel_reseller_capacity_settings(panel: &Panels) -> (bool, i64) {
    match feature_settings(panel)
        .get(FEATURE_RESELLER_CAPACITY)
        .and_then(Value::as_object)
    {
        Some(raw) => (
            raw.get("enabled").is_some_and(json_truthy),
            non_negative_int(raw.get("price_per_user"), CAPACITY_PRICE_DEFAULT),
        ),
        None => (false, CAPACITY_PRICE_DEFAULT),
    }
}

pub fn apply_reseller_patch(
    panel: &Panels,
    reseller_enabled: bool,
    buttons: &Map<String, Value>,
) -> Map<String, Value> {
    let mut feature = feature_settings(panel);
    let mut sales = flags_from(feature.get(FEATURE_SALES), &SALES_DEFAULTS);
    sales.insert("reseller_enabled".into(), Value::Bool(reseller_enabled));
    feature.insert(FEATURE_SALES.into(), Value::Object(sales));
    if !buttons.is_empty() {
        let mut current = flags_from(feature.get(FEATURE_RESELLER_BUTTONS), &RESELLER_BUTTON_DEFAULTS);
        for (key, value) in buttons {
            current.insert(key.clone(), value.clone());
        }
        feature.insert(FEATURE_RESELLER_BUTTONS.into(), Value::Object(current));
    }
    feature
}

fn subscription_value(panel: &Panels, key: &str) -> Option<Value> {
    panel
        .subscription_settings
        .as_object()
        .and_then(|map| map.get(key))
        .cloned()
}

fn py_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

pub fn panel_login_url(panel: &Panels) -> String {
    let base = panel.base_url.trim_end_matches('/').to_string();
    let extra = match subscription_value(panel, "admin_login_path") {
        Some(value) if json_truthy(&value) => py_text(&value).trim().to_string(),
        _ => String::new(),
    };
    if extra.is_empty() {
        return base;
    }
    if extra.starts_with("http://") || extra.starts_with("https://") {
        return extra.trim_end_matches('/').to_string();
    }
    format!("{base}/{}", extra.trim_start_matches('/'))
}
