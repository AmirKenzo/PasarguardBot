use pgb_domain::format::PyNum;
use pgb_domain::models::Panels;
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::panels::{
    default_button_settings, default_subscription_settings, default_test_settings, parse_group_ids_value,
};
use serde_json::{Map, Value};

use crate::payments::support::{parse_py_float, py_int, py_str, truthy};

const LEGACY_BUTTONS: [(&str, &str); 13] = [
    ("btn_zaman", "time"),
    ("btn_hajm", "volume"),
    ("btn_tamdid", "renew"),
    ("btn_change_sub", "change_subscription"),
    ("btn_other_links", "other_links"),
    ("btn_change_link", "change_link"),
    ("btn_copy_link", "copy_link"),
    ("btn_qr", "qr"),
    ("btn_transfer", "transfer"),
    ("btn_clients", "clients"),
    ("btn_usage_chart", "usage_chart"),
    ("btn_info", "info"),
    ("btn_del_service", "delete_service"),
];

pub const LOCATIONS_MODE_AUTO: &str = "auto";
pub const LOCATIONS_MODE_MANUAL: &str = "manual";
pub const LOCATIONS_MODE_HIDDEN: &str = "hidden";

fn merged(raw: &Value, defaults: Map<String, Value>) -> Map<String, Value> {
    let mut out = defaults;
    if let Value::Object(map) = raw {
        for (key, value) in map {
            out.insert(key.clone(), value.clone());
        }
    }
    out
}

pub fn button_settings(panel: &Panels) -> Map<String, Value> {
    merged(&panel.button_settings, default_button_settings())
}

pub fn subscription_settings(panel: &Panels) -> Map<String, Value> {
    merged(&panel.subscription_settings, default_subscription_settings())
}

pub fn panel_supports_button(panel: &Panels, legacy_attr: &str) -> bool {
    match legacy_attr {
        "btn_usage_chart" => panel.kind().supports_usage_chart(),
        "btn_clients" => panel.kind().supports_client_list(),
        _ => true,
    }
}

pub fn panel_button_enabled(panel: &Panels, legacy_attr: &str) -> bool {
    if !panel_supports_button(panel, legacy_attr) {
        return false;
    }
    let key = LEGACY_BUTTONS
        .iter()
        .find(|(attr, _)| *attr == legacy_attr)
        .map_or(legacy_attr, |(_, key)| key);
    button_settings(panel).get(key).is_none_or(truthy)
}

pub fn panel_display_mode(panel: &Panels) -> String {
    match subscription_settings(panel).get("display_mode") {
        Some(value) if truthy(value) => py_str(value),
        _ => "classic".to_string(),
    }
}

pub fn panel_default_group_ids(panel: &Panels) -> Vec<i64> {
    parse_group_ids_value(
        subscription_settings(panel)
            .get("default_group_ids")
            .unwrap_or(&Value::Null),
    )
}

pub fn test_settings(panel: &Panels) -> Map<String, Value> {
    merged(&panel.test_settings, default_test_settings())
}

fn value_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        Value::Number(number) => number.as_f64(),
        Value::String(text) => parse_py_float(text),
        _ => None,
    }
}

pub fn panel_test_volume_gb(panel: &Panels) -> f64 {
    match test_settings(panel).get("volume_gb") {
        Some(value) if truthy(value) => value_f64(value).unwrap_or(2.0),
        _ => 2.0,
    }
}

pub fn panel_test_duration_days(panel: &Panels) -> i64 {
    match test_settings(panel).get("duration_days") {
        Some(value) if truthy(value) => py_int(value).unwrap_or(3),
        _ => 3,
    }
}

pub fn panel_node_prefixes(panel: &Panels) -> Vec<String> {
    match subscription_settings(panel).get("node_prefixes") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| py_strip(&py_str(item)).to_string())
            .filter(|item| !item.is_empty())
            .collect(),
        Some(Value::String(text)) => text
            .split(',')
            .map(|part| py_strip(part).to_string())
            .filter(|part| !part.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

pub fn panel_show_prefixes_in_locations(panel: &Panels) -> bool {
    subscription_settings(panel)
        .get("show_prefixes_in_locations")
        .is_none_or(truthy)
}

pub fn panel_locations_mode(panel: &Panels) -> String {
    let mode = match subscription_settings(panel).get("locations_mode") {
        Some(value) if truthy(value) => py_str(value),
        _ => LOCATIONS_MODE_AUTO.to_string(),
    };
    if [LOCATIONS_MODE_AUTO, LOCATIONS_MODE_MANUAL, LOCATIONS_MODE_HIDDEN].contains(&mode.as_str()) {
        mode
    } else {
        LOCATIONS_MODE_AUTO.to_string()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct VolumeUpgradePlan {
    pub id: i64,
    pub storage_gb: PyNum,
    pub price: i64,
    pub display_button_text: Option<String>,
    pub button_style: Option<String>,
    pub button_icon: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeUpgradePlan {
    pub id: i64,
    pub duration_days: i64,
    pub price: i64,
    pub display_button_text: Option<String>,
    pub button_style: Option<String>,
    pub button_icon: Option<i64>,
}

fn service_upgrade_plans(panel: &Panels, key: &str) -> Vec<Value> {
    let Some(Value::Object(namespace)) = panel
        .feature_settings
        .as_object()
        .and_then(|feature| feature.get("service_upgrade"))
    else {
        return Vec::new();
    };
    match namespace.get(key) {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    }
}

fn int_or_zero(value: Option<&Value>) -> Option<i64> {
    match value {
        Some(value) if truthy(value) => py_int(value),
        _ => Some(0),
    }
}

fn float_or_zero(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(value) if truthy(value) => match value {
            Value::Number(number) => number.as_f64(),
            Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
            Value::String(text) => parse_py_float(text),
            _ => None,
        },
        _ => Some(0.0),
    }
}

fn plan_display_text(raw: &Map<String, Value>) -> Option<String> {
    match raw.get("display_button_text") {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

fn plan_button_style(raw: &Map<String, Value>) -> Option<String> {
    match raw.get("button_style") {
        Some(Value::String(style)) => Some(style.clone()),
        Some(value) if truthy(value) => Some(py_str(value)),
        _ => None,
    }
}

fn plan_button_icon(raw: &Map<String, Value>) -> Option<i64> {
    raw.get("button_icon")
        .filter(|value| truthy(value))
        .and_then(py_int)
}

fn normalize_volume_plan(raw: &Value) -> Option<VolumeUpgradePlan> {
    let raw = raw.as_object()?;
    let id = int_or_zero(raw.get("id"))?;
    let storage_gb = float_or_zero(raw.get("storage_gb"))?;
    let price = int_or_zero(raw.get("price"))?;
    if id <= 0 || storage_gb <= 0.0 || price < 0 {
        return None;
    }
    let storage_gb = if storage_gb.fract() == 0.0 && storage_gb.abs() < 9.0e18 {
        PyNum::Int(storage_gb as i64)
    } else {
        PyNum::Float(storage_gb)
    };
    Some(VolumeUpgradePlan {
        id,
        storage_gb,
        price,
        display_button_text: plan_display_text(raw),
        button_style: plan_button_style(raw),
        button_icon: plan_button_icon(raw),
    })
}

fn normalize_time_plan(raw: &Value) -> Option<TimeUpgradePlan> {
    let raw = raw.as_object()?;
    let id = int_or_zero(raw.get("id"))?;
    let duration_days = int_or_zero(raw.get("duration_days"))?;
    let price = int_or_zero(raw.get("price"))?;
    if id <= 0 || duration_days <= 0 || price < 0 {
        return None;
    }
    Some(TimeUpgradePlan {
        id,
        duration_days,
        price,
        display_button_text: plan_display_text(raw),
        button_style: plan_button_style(raw),
        button_icon: plan_button_icon(raw),
    })
}

pub fn panel_volume_plans(panel: &Panels) -> Vec<VolumeUpgradePlan> {
    let mut plans: Vec<VolumeUpgradePlan> = service_upgrade_plans(panel, "volume_plans")
        .iter()
        .filter_map(normalize_volume_plan)
        .collect();
    plans.sort_by(|a, b| a.storage_gb.as_f64().total_cmp(&b.storage_gb.as_f64()));
    plans
}

pub fn panel_time_plans(panel: &Panels) -> Vec<TimeUpgradePlan> {
    let mut plans: Vec<TimeUpgradePlan> = service_upgrade_plans(panel, "time_plans")
        .iter()
        .filter_map(normalize_time_plan)
        .collect();
    plans.sort_by_key(|plan| plan.duration_days);
    plans
}

pub fn panel_has_volume_plans(panel: &Panels) -> bool {
    !panel_volume_plans(panel).is_empty()
}

pub fn panel_has_time_plans(panel: &Panels) -> bool {
    !panel_time_plans(panel).is_empty()
}

pub fn get_panel_volume_plan(panel: &Panels, plan_id: i64) -> Option<VolumeUpgradePlan> {
    panel_volume_plans(panel)
        .into_iter()
        .find(|plan| plan.id == plan_id)
}

pub fn get_panel_time_plan(panel: &Panels, plan_id: i64) -> Option<TimeUpgradePlan> {
    panel_time_plans(panel)
        .into_iter()
        .find(|plan| plan.id == plan_id)
}
