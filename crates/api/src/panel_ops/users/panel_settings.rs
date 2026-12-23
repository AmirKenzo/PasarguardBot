use pgb_domain::db::json_truthy;
use pgb_domain::models::Panels;
use pgb_domain::repo::panels as panel_repo;
use pgb_services::panels::feature_settings::feature_settings;
pub use pgb_services::panels::feature_settings::{
    get_manual_locations_text, save_manual_locations_text, validate_locations_text, validate_node_prefix,
};
use serde_json::{Map, Value, json};

pub const NODE_PREFIXES_MAX_ITEMS: usize = 20;
const LOCATIONS_MODES: [&str; 3] = ["auto", "manual", "hidden"];

const FEATURE_SERVICE_UPGRADE: &str = "service_upgrade";
const FEATURE_SALES: &str = "sales";
const FEATURE_RESELLER_BUTTONS: &str = "reseller_buttons";
const FEATURE_CUSTOM_BUY: &str = "custom_buy";
const FEATURE_RESELLER_CAPACITY: &str = "reseller_user_capacity";

const SALES_FLAGS: [(&str, bool); 2] = [("shop_enabled", true), ("reseller_enabled", true)];
const RESELLER_BUTTONS: [&str; 9] = [
    "credentials",
    "change_password",
    "toggle_status",
    "usage_report",
    "usage_cap",
    "buy_user_capacity",
    "extra_days",
    "extra_volume",
    "delete",
];

pub fn py_int(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(flag) => Some(i64::from(*flag)),
        Value::Number(number) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .filter(|float| float.is_finite())
                .map(|float| float.trunc() as i64)
        }),
        Value::String(text) => pgb_api_int(text),
        _ => None,
    }
}

fn pgb_api_int(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    let digits = trimmed.replace('_', "");
    if trimmed.contains('.') || digits.is_empty() {
        return None;
    }
    digits.parse::<i64>().ok()
}

pub fn py_float(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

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
    merged(&panel.button_settings, panel_repo::default_button_settings())
}

pub fn subscription_settings(panel: &Panels) -> Map<String, Value> {
    merged(
        &panel.subscription_settings,
        panel_repo::default_subscription_settings(),
    )
}

pub fn test_settings(panel: &Panels) -> Map<String, Value> {
    merged(&panel.test_settings, panel_repo::default_test_settings())
}

pub fn renewal_settings(panel: &Panels) -> Map<String, Value> {
    merged(&panel.renewal_settings, panel_repo::default_renewal_settings())
}

fn truthy_or(map: &Map<String, Value>, key: &str, default: bool) -> bool {
    map.get(key).map_or(default, json_truthy)
}

pub fn panel_test_flag(panel: &Panels) -> bool {
    truthy_or(&test_settings(panel), "enabled", false)
}

pub fn panel_test_volume_gb(panel: &Panels) -> f64 {
    match test_settings(panel).get("volume_gb") {
        Some(value) if json_truthy(value) => py_float(value).unwrap_or(2.0),
        _ => 2.0,
    }
}

pub fn panel_test_duration_days(panel: &Panels) -> i64 {
    match test_settings(panel).get("duration_days") {
        Some(value) if json_truthy(value) => py_int(value).unwrap_or(3),
        _ => 3,
    }
}

fn flags_from(raw: Option<&Value>, flags: &[(&str, bool)]) -> Map<String, Value> {
    let mut out: Map<String, Value> = flags
        .iter()
        .map(|(key, default)| ((*key).to_string(), Value::Bool(*default)))
        .collect();
    if let Some(Value::Object(raw)) = raw {
        for (key, default) in flags {
            out.insert(
                (*key).to_string(),
                Value::Bool(raw.get(*key).map_or(*default, json_truthy)),
            );
        }
    }
    out
}

pub fn panel_sales_settings(panel: &Panels) -> Map<String, Value> {
    sales_from_feature(&feature_settings(panel))
}

fn sales_from_feature(feature: &Map<String, Value>) -> Map<String, Value> {
    flags_from(feature.get(FEATURE_SALES), &SALES_FLAGS)
}

pub fn panel_shop_sale_flag(panel: &Panels) -> bool {
    truthy_or(&panel_sales_settings(panel), "shop_enabled", true)
}

pub fn panel_reseller_sale_flag(panel: &Panels) -> bool {
    panel.kind().supports_resellers() && truthy_or(&panel_sales_settings(panel), "reseller_enabled", true)
}

fn reseller_buttons_from_feature(feature: &Map<String, Value>) -> Map<String, Value> {
    let flags: Vec<(&str, bool)> = RESELLER_BUTTONS.iter().map(|key| (*key, true)).collect();
    flags_from(feature.get(FEATURE_RESELLER_BUTTONS), &flags)
}

pub fn panel_reseller_button_settings(panel: &Panels) -> Map<String, Value> {
    reseller_buttons_from_feature(&feature_settings(panel))
}

fn non_negative_int(value: Option<&Value>, default: i64) -> i64 {
    match value.and_then(py_int) {
        Some(number) if number >= 0 => number,
        _ => default,
    }
}

fn positive_number(value: Option<&Value>, default: f64) -> f64 {
    match value.and_then(py_float) {
        Some(number) if number > 0.0 => number,
        _ => default,
    }
}

fn custom_buy_defaults() -> Map<String, Value> {
    let Value::Object(map) = json!({
        "enabled": false,
        "price_per_gb": 0,
        "price_per_day": 0,
        "min_gb": 1,
        "max_gb": 1000,
        "min_days": 1,
        "max_days": 365,
        "ip_limit": 0,
    }) else {
        unreachable!()
    };
    map
}

fn normalize_custom_buy(raw: Option<&Value>) -> Map<String, Value> {
    let Some(Value::Object(raw)) = raw else {
        return custom_buy_defaults();
    };
    let mut out = Map::new();
    out.insert(
        "enabled".into(),
        Value::Bool(raw.get("enabled").is_some_and(json_truthy)),
    );
    for (key, default) in [("price_per_gb", 0), ("price_per_day", 0)] {
        out.insert(key.into(), json!(non_negative_int(raw.get(key), default)));
    }
    for (key, default) in [("min_gb", 1.0), ("max_gb", 1000.0)] {
        let value = positive_number(raw.get(key), default);
        let stored = match raw.get(key).and_then(py_float) {
            Some(number) if number > 0.0 => json!(value),
            _ => json!(default as i64),
        };
        out.insert(key.into(), stored);
    }
    for (key, default) in [("min_days", 1), ("max_days", 365)] {
        out.insert(key.into(), json!(non_negative_int(raw.get(key), default).max(1)));
    }
    out.insert("ip_limit".into(), json!(non_negative_int(raw.get("ip_limit"), 0)));
    out
}

pub fn panel_custom_buy_settings(panel: &Panels) -> Map<String, Value> {
    normalize_custom_buy(feature_settings(panel).get(FEATURE_CUSTOM_BUY))
}

fn int_or_float(value: f64) -> Value {
    if value == value.trunc() && value.is_finite() {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn compact_custom_buy(namespace: &Map<String, Value>) -> Option<Map<String, Value>> {
    let defaults = custom_buy_defaults();
    let mut compact = Map::new();
    let enabled = namespace.get("enabled").is_some_and(json_truthy);
    if enabled {
        compact.insert("enabled".into(), Value::Bool(true));
    }
    for key in [
        "price_per_gb",
        "price_per_day",
        "min_days",
        "max_days",
        "ip_limit",
    ] {
        let default = defaults[key].as_i64().unwrap_or(0);
        let value = non_negative_int(namespace.get(key), default);
        if value != default {
            compact.insert(key.into(), json!(value));
        }
    }
    for key in ["min_gb", "max_gb"] {
        let default = defaults[key].as_f64().unwrap_or(0.0);
        let value = positive_number(namespace.get(key), default);
        if value != default {
            compact.insert(key.into(), int_or_float(value));
        }
    }
    (!compact.is_empty()).then_some(compact)
}

fn update_custom_buy(feature: &mut Map<String, Value>, updates: &Map<String, Value>) {
    let mut current = normalize_custom_buy(feature.get(FEATURE_CUSTOM_BUY));
    for (key, value) in updates {
        if current.contains_key(key) {
            current.insert(key.clone(), value.clone());
        }
    }
    let number = |map: &Map<String, Value>, key: &str| map.get(key).and_then(py_float);
    if number(&current, "max_gb") < number(&current, "min_gb") {
        let min = current["min_gb"].clone();
        current.insert("max_gb".into(), min);
    }
    if number(&current, "max_days") < number(&current, "min_days") {
        let min = current["min_days"].clone();
        current.insert("max_days".into(), min);
    }
    match compact_custom_buy(&current) {
        Some(compact) => {
            feature.insert(FEATURE_CUSTOM_BUY.into(), Value::Object(compact));
        }
        None => {
            feature.remove(FEATURE_CUSTOM_BUY);
        }
    }
}

pub fn panel_reseller_capacity_settings(panel: &Panels) -> Map<String, Value> {
    let feature = feature_settings(panel);
    let mut out = Map::new();
    match feature.get(FEATURE_RESELLER_CAPACITY) {
        Some(Value::Object(raw)) => {
            out.insert(
                "enabled".into(),
                Value::Bool(raw.get("enabled").is_some_and(json_truthy)),
            );
            out.insert(
                "price_per_user".into(),
                json!(non_negative_int(raw.get("price_per_user"), 2000)),
            );
        }
        _ => {
            out.insert("enabled".into(), Value::Bool(false));
            out.insert("price_per_user".into(), json!(2000));
        }
    }
    out
}

pub fn panel_expired_grace_days(panel: &Panels) -> i64 {
    match renewal_settings(panel).get("expired_grace_days").and_then(py_int) {
        Some(days) => days.clamp(1, 365),
        None => 3,
    }
}

pub fn panel_default_group_ids(panel: &Panels) -> Vec<i64> {
    panel_repo::parse_group_ids_value(
        subscription_settings(panel)
            .get("default_group_ids")
            .unwrap_or(&Value::Null),
    )
}

pub fn panel_user_limit(panel: &Panels) -> Option<i64> {
    match subscription_settings(panel).get("user_limit") {
        None | Some(Value::Null) => None,
        Some(value) => py_int(value),
    }
}

pub fn panel_display_mode(panel: &Panels) -> String {
    match subscription_settings(panel).get("display_mode") {
        Some(value) if json_truthy(value) => py_str(value),
        _ => "classic".into(),
    }
}

pub fn parse_node_prefixes_value(raw: &Value) -> Vec<String> {
    match raw {
        Value::Array(items) => items
            .iter()
            .map(|item| py_str(item).trim().to_string())
            .filter(|item| !item.is_empty())
            .collect(),
        Value::String(text) => text
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

pub fn panel_node_prefixes(panel: &Panels) -> Vec<String> {
    parse_node_prefixes_value(
        subscription_settings(panel)
            .get("node_prefixes")
            .unwrap_or(&Value::Null),
    )
}

pub fn panel_show_prefixes_in_locations(panel: &Panels) -> bool {
    truthy_or(&subscription_settings(panel), "show_prefixes_in_locations", true)
}

pub fn panel_locations_mode(panel: &Panels) -> String {
    let mode = match subscription_settings(panel).get("locations_mode") {
        Some(value) if json_truthy(value) => py_str(value),
        _ => "auto".into(),
    };
    if LOCATIONS_MODES.contains(&mode.as_str()) {
        mode
    } else {
        "auto".into()
    }
}

pub fn panel_subscription_link_mode(panel: &Panels) -> String {
    let mode = match subscription_settings(panel).get("link_mode") {
        Some(value) if json_truthy(value) => py_str(value),
        _ => "both".into(),
    };
    if ["both", "main", "tunnel"].contains(&mode.as_str()) {
        mode
    } else {
        "both".into()
    }
}

pub fn panel_single_config_link_indexes(panel: &Panels) -> String {
    match subscription_settings(panel).get("single_config_link_indexes") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) if text.is_empty() => String::new(),
        Some(value) => py_str(value),
    }
}

pub fn panel_admin_login_path(panel: &Panels) -> String {
    match subscription_settings(panel).get("admin_login_path") {
        Some(value) if json_truthy(value) => py_str(value).trim().to_string(),
        _ => String::new(),
    }
}

pub fn py_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Null => "None".into(),
        Value::Number(number) => match number.as_f64() {
            Some(float) if number.is_f64() => pgb_domain::pyfmt::float_repr(float),
            _ => number.to_string(),
        },
        other => pgb_domain::pyfmt::json_dumps_unicode(other),
    }
}

fn normalize_upgrade_plan(raw: &Value, value_key: &str) -> Option<Map<String, Value>> {
    let Value::Object(raw) = raw else {
        return None;
    };
    let field = |key: &str| raw.get(key).filter(|value| json_truthy(value));
    let plan_id = match field("id") {
        Some(value) => py_int(value)?,
        None => 0,
    };
    let price = match field("price") {
        Some(value) => py_int(value)?,
        None => 0,
    };
    let amount = if value_key == "storage_gb" {
        let storage = match field(value_key) {
            Some(value) => py_float(value)?,
            None => 0.0,
        };
        if storage <= 0.0 {
            return None;
        }
        int_or_float(storage)
    } else {
        let days = match field(value_key) {
            Some(value) => py_int(value)?,
            None => 0,
        };
        if days <= 0 {
            return None;
        }
        json!(days)
    };
    if plan_id <= 0 || price < 0 {
        return None;
    }
    let mut plan = Map::new();
    plan.insert("id".into(), json!(plan_id));
    plan.insert(value_key.into(), amount);
    plan.insert("price".into(), json!(price));
    if let Some(text) = raw.get("display_button_text").filter(|v| json_truthy(v)) {
        plan.insert("display_button_text".into(), text.clone());
    }
    if let Some(style) = raw.get("button_style") {
        plan.insert("button_style".into(), style.clone());
    }
    if let Some(icon) = raw.get("button_icon").filter(|v| json_truthy(v)) {
        plan.insert("button_icon".into(), icon.clone());
    }
    Some(plan)
}

fn sort_key(plan: &Map<String, Value>, value_key: &str) -> f64 {
    plan.get(value_key).and_then(py_float).unwrap_or(0.0)
}

fn normalized_plans(
    namespace: &Map<String, Value>,
    list_key: &str,
    value_key: &str,
) -> Vec<Map<String, Value>> {
    let mut plans: Vec<Map<String, Value>> = match namespace.get(list_key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| normalize_upgrade_plan(item, value_key))
            .collect(),
        _ => Vec::new(),
    };
    plans.sort_by(|a, b| {
        sort_key(a, value_key)
            .partial_cmp(&sort_key(b, value_key))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    plans
}

fn service_upgrade(panel: &Panels) -> Map<String, Value> {
    match feature_settings(panel).get(FEATURE_SERVICE_UPGRADE) {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    }
}

pub fn panel_volume_plans(panel: &Panels) -> Vec<Map<String, Value>> {
    normalized_plans(&service_upgrade(panel), "volume_plans", "storage_gb")
}

pub fn panel_time_plans(panel: &Panels) -> Vec<Map<String, Value>> {
    normalized_plans(&service_upgrade(panel), "time_plans", "duration_days")
}

fn replace_plans(
    existing: &[Map<String, Value>],
    incoming: &[Map<String, Value>],
    value_key: &str,
) -> Vec<Value> {
    let mut next_id = existing
        .iter()
        .filter_map(|plan| plan.get("id").and_then(py_int))
        .max()
        .map_or(1, |max| max + 1);
    let mut used: Vec<i64> = Vec::new();
    let mut result = Vec::new();
    for item in incoming {
        let mut plan_id = item.get("id").and_then(py_int).unwrap_or(0);
        let found = existing
            .iter()
            .rev()
            .find(|plan| plan.get("id").and_then(py_int) == Some(plan_id));
        let mut plan = match found {
            Some(plan) if !used.contains(&plan_id) => plan.clone(),
            _ => {
                plan_id = next_id;
                next_id += 1;
                let mut fresh = Map::new();
                fresh.insert("id".into(), json!(plan_id));
                fresh
            }
        };
        used.push(plan_id);
        plan.insert(
            value_key.into(),
            item.get(value_key).cloned().unwrap_or(Value::Null),
        );
        plan.insert(
            "price".into(),
            json!(item.get("price").and_then(py_int).unwrap_or(0)),
        );
        result.push(Value::Object(plan));
    }
    result
}

fn compact_plan_list(items: &[Value], value_key: &str) -> Vec<Value> {
    let mut plans: Vec<Map<String, Value>> = items
        .iter()
        .filter_map(|item| normalize_upgrade_plan(item, value_key))
        .collect();
    plans.sort_by(|a, b| {
        sort_key(a, value_key)
            .partial_cmp(&sort_key(b, value_key))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    plans.into_iter().map(Value::Object).collect()
}

fn replace_service_upgrade_plans(
    feature: &mut Map<String, Value>,
    volume_plans: Option<&[Map<String, Value>]>,
    time_plans: Option<&[Map<String, Value>]>,
) {
    let mut namespace = match feature.get(FEATURE_SERVICE_UPGRADE) {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    if let Some(incoming) = volume_plans {
        let existing = normalized_existing(&namespace, "volume_plans", "storage_gb");
        namespace.insert(
            "volume_plans".into(),
            Value::Array(replace_plans(&existing, incoming, "storage_gb")),
        );
    }
    if let Some(incoming) = time_plans {
        let existing = normalized_existing(&namespace, "time_plans", "duration_days");
        namespace.insert(
            "time_plans".into(),
            Value::Array(replace_plans(&existing, incoming, "duration_days")),
        );
    }
    let mut compact = Map::new();
    for (list_key, value_key) in [("volume_plans", "storage_gb"), ("time_plans", "duration_days")] {
        if let Some(Value::Array(items)) = namespace.get(list_key) {
            let plans = compact_plan_list(items, value_key);
            if !plans.is_empty() {
                compact.insert(list_key.into(), Value::Array(plans));
            }
        }
    }
    if compact.is_empty() {
        feature.remove(FEATURE_SERVICE_UPGRADE);
    } else {
        feature.insert(FEATURE_SERVICE_UPGRADE.into(), Value::Object(compact));
    }
}

fn normalized_existing(
    namespace: &Map<String, Value>,
    list_key: &str,
    value_key: &str,
) -> Vec<Map<String, Value>> {
    match namespace.get(list_key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| normalize_upgrade_plan(item, value_key))
            .collect(),
        _ => Vec::new(),
    }
}

fn merge_into(base: Map<String, Value>, patch: &Map<String, Value>) -> Map<String, Value> {
    let mut out = base;
    for (key, value) in patch {
        out.insert(key.clone(), value.clone());
    }
    out
}

pub struct FeaturePatch<'a> {
    pub sales: Option<&'a Map<String, Value>>,
    pub custom_buy: Option<&'a Map<String, Value>>,
    pub reseller_buttons: Option<&'a Map<String, Value>>,
    pub volume_plans: Option<&'a [Map<String, Value>]>,
    pub time_plans: Option<&'a [Map<String, Value>]>,
}

pub fn apply_feature_settings_patch(panel: &Panels, patch: FeaturePatch<'_>) -> Map<String, Value> {
    let mut feature = feature_settings(panel);
    if patch.volume_plans.is_some() || patch.time_plans.is_some() {
        replace_service_upgrade_plans(&mut feature, patch.volume_plans, patch.time_plans);
    }
    if let Some(sales) = patch.sales.filter(|map| !map.is_empty()) {
        let merged = merge_into(sales_from_feature(&feature), sales);
        feature.insert(FEATURE_SALES.into(), Value::Object(merged));
    }
    if let Some(custom_buy) = patch.custom_buy.filter(|map| !map.is_empty()) {
        update_custom_buy(&mut feature, custom_buy);
    }
    if let Some(buttons) = patch.reseller_buttons.filter(|map| !map.is_empty()) {
        let merged = merge_into(reseller_buttons_from_feature(&feature), buttons);
        feature.insert(FEATURE_RESELLER_BUTTONS.into(), Value::Object(merged));
    }
    feature
}
