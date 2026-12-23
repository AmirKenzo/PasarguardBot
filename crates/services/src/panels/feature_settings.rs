use pgb_core::i18n::{fa, is_text, tr};
use pgb_domain::models::Panels;
use pgb_domain::repo::bot_texts;
use serde_json::{Map, Value, json};

use crate::Ctx;
use crate::payments::support::{parse_py_float, py_int, py_str, truthy};
use crate::webapp::panel_settings::subscription_settings;

pub const FEATURE_SERVICE_UPGRADE: &str = "service_upgrade";
pub const FEATURE_SALES: &str = "sales";
pub const FEATURE_RESELLER_BUTTONS: &str = "reseller_buttons";
pub const FEATURE_CUSTOM_BUY: &str = "custom_buy";
pub const FEATURE_RESELLER_CAPACITY: &str = "reseller_user_capacity";

pub const NODE_PREFIX_MAX_LENGTH: usize = 32;

pub const LOCATIONS_MODE_AUTO: &str = "auto";
pub const LOCATIONS_MODE_MANUAL: &str = "manual";
pub const LOCATIONS_MODE_HIDDEN: &str = "hidden";
pub const LOCATIONS_MODES: [&str; 3] = [LOCATIONS_MODE_AUTO, LOCATIONS_MODE_MANUAL, LOCATIONS_MODE_HIDDEN];
pub const LOCATIONS_TEXT_MAX_LENGTH: usize = 3000;
const LOCATIONS_TEXT_LANG: &str = "fa";
const LOCATIONS_MAX_ITEMS: usize = 50;
const LOCATION_MAX_LENGTH: usize = 48;

const DEFAULT_FEATURE_SALES: [(&str, bool); 2] = [("shop_enabled", true), ("reseller_enabled", true)];

pub const DEFAULT_RESELLER_BUTTON_SETTINGS: [(&str, bool); 9] = [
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

const CUSTOM_BUY_INT_KEYS: [(&str, i64); 5] = [
    ("price_per_gb", 0),
    ("price_per_day", 0),
    ("min_days", 1),
    ("max_days", 365),
    ("ip_limit", 0),
];
const CUSTOM_BUY_FLOAT_KEYS: [(&str, f64); 2] = [("min_gb", 1.0), ("max_gb", 1000.0)];
const DEFAULT_RESELLER_CAPACITY_PRICE: i64 = 2000;

pub fn locations_mode_label(mode: &str) -> &'static str {
    match mode {
        LOCATIONS_MODE_MANUAL => fa("panel_options.locations_manual"),
        LOCATIONS_MODE_HIDDEN => fa("panel_options.locations_hidden"),
        _ => fa("panel_options.locations_auto"),
    }
}

pub fn feature_settings(panel: &Panels) -> Map<String, Value> {
    match &panel.feature_settings {
        Value::Object(map) => map.clone(),
        _ => Map::new(),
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

fn int_or_float(value: f64) -> Value {
    if value.is_finite() && value == value.trunc() && value.abs() < 9.0e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn flags_from(raw: Option<&Value>, defaults: &[(&str, bool)]) -> Map<String, Value> {
    let stored = raw.and_then(Value::as_object);
    defaults
        .iter()
        .map(|(flag, default)| {
            let value = stored.and_then(|map| map.get(*flag)).map_or(*default, truthy);
            ((*flag).to_string(), Value::Bool(value))
        })
        .collect()
}

fn defaults_map(defaults: &[(&str, bool)]) -> Map<String, Value> {
    defaults
        .iter()
        .map(|(flag, default)| ((*flag).to_string(), Value::Bool(*default)))
        .collect()
}

fn present_flags(value: &Map<String, Value>, defaults: &[(&str, bool)]) -> Map<String, Value> {
    defaults
        .iter()
        .filter_map(|(flag, _)| {
            value
                .get(*flag)
                .map(|item| ((*flag).to_string(), Value::Bool(truthy(item))))
        })
        .collect()
}

pub fn panel_reseller_button_settings(panel: &Panels) -> Map<String, Value> {
    flags_from(
        feature_settings(panel).get(FEATURE_RESELLER_BUTTONS),
        &DEFAULT_RESELLER_BUTTON_SETTINGS,
    )
}

pub fn toggle_panel_sales_setting(settings: &mut Map<String, Value>, key: &str) {
    let mut sales = flags_from(settings.get(FEATURE_SALES), &DEFAULT_FEATURE_SALES);
    let current = sales.get(key).is_some_and(truthy);
    sales.insert(key.to_string(), Value::Bool(!current));
    settings.insert(FEATURE_SALES.to_string(), Value::Object(sales));
}

pub fn toggle_panel_reseller_button_setting(settings: &mut Map<String, Value>, key: &str) {
    let mut buttons = flags_from(
        settings.get(FEATURE_RESELLER_BUTTONS),
        &DEFAULT_RESELLER_BUTTON_SETTINGS,
    );
    let Some(current) = buttons.get(key).map(truthy) else {
        return;
    };
    buttons.insert(key.to_string(), Value::Bool(!current));
    settings.insert(FEATURE_RESELLER_BUTTONS.to_string(), Value::Object(buttons));
}

fn normalize_custom_buy(raw: Option<&Value>) -> Map<String, Value> {
    let raw = raw.and_then(Value::as_object);
    let mut out = Map::new();
    out.insert(
        "enabled".into(),
        Value::Bool(raw.and_then(|map| map.get("enabled")).is_some_and(truthy)),
    );
    let get = |key: &str| raw.and_then(|map| map.get(key));
    out.insert(
        "price_per_gb".into(),
        json!(non_negative_int(get("price_per_gb"), 0)),
    );
    out.insert(
        "price_per_day".into(),
        json!(non_negative_int(get("price_per_day"), 0)),
    );
    out.insert("min_gb".into(), json!(positive_number(get("min_gb"), 1.0)));
    out.insert("max_gb".into(), json!(positive_number(get("max_gb"), 1000.0)));
    out.insert(
        "min_days".into(),
        json!(non_negative_int(get("min_days"), 1).max(1)),
    );
    out.insert(
        "max_days".into(),
        json!(non_negative_int(get("max_days"), 365).max(1)),
    );
    out.insert("ip_limit".into(), json!(non_negative_int(get("ip_limit"), 0)));
    out
}

fn compact_custom_buy(namespace: &Map<String, Value>) -> Option<Map<String, Value>> {
    let mut compact = Map::new();
    let enabled = namespace.get("enabled").is_some_and(truthy);
    if enabled {
        compact.insert("enabled".into(), Value::Bool(true));
    }
    for (key, default) in CUSTOM_BUY_INT_KEYS {
        let value = non_negative_int(namespace.get(key), default);
        if value != default {
            compact.insert(key.into(), json!(value));
        }
    }
    for (key, default) in CUSTOM_BUY_FLOAT_KEYS {
        let value = positive_number(namespace.get(key), default);
        if value != default {
            compact.insert(key.into(), int_or_float(value));
        }
    }
    (!compact.is_empty()).then_some(compact)
}

pub enum CustomBuyField {
    Enabled(bool),
    PricePerGb(i64),
    PricePerDay(i64),
}

pub fn update_custom_buy_in_feature_settings(feature: &mut Map<String, Value>, update: CustomBuyField) {
    let mut current = normalize_custom_buy(feature.get(FEATURE_CUSTOM_BUY));
    match update {
        CustomBuyField::Enabled(value) => current.insert("enabled".into(), Value::Bool(value)),
        CustomBuyField::PricePerGb(value) => current.insert("price_per_gb".into(), json!(value)),
        CustomBuyField::PricePerDay(value) => current.insert("price_per_day".into(), json!(value)),
    };
    let min_gb = current.get("min_gb").and_then(number_of).unwrap_or(1.0);
    let max_gb = current.get("max_gb").and_then(number_of).unwrap_or(1000.0);
    if max_gb < min_gb {
        current.insert("max_gb".into(), json!(min_gb));
    }
    let min_days = current.get("min_days").and_then(py_int).unwrap_or(1);
    let max_days = current.get("max_days").and_then(py_int).unwrap_or(365);
    if max_days < min_days {
        current.insert("max_days".into(), json!(min_days));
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

pub fn toggle_custom_buy_enabled(feature: &mut Map<String, Value>) {
    let current = normalize_custom_buy(feature.get(FEATURE_CUSTOM_BUY));
    let enabled = current.get("enabled").is_some_and(truthy);
    update_custom_buy_in_feature_settings(feature, CustomBuyField::Enabled(!enabled));
}

fn compact_reseller_capacity(namespace: &Map<String, Value>) -> Option<Map<String, Value>> {
    let mut compact = Map::new();
    if namespace.get("enabled").is_some_and(truthy) {
        compact.insert("enabled".into(), Value::Bool(true));
    }
    let price = non_negative_int(namespace.get("price_per_user"), DEFAULT_RESELLER_CAPACITY_PRICE);
    if price != DEFAULT_RESELLER_CAPACITY_PRICE {
        compact.insert("price_per_user".into(), json!(price));
    }
    (!compact.is_empty()).then_some(compact)
}

const VOLUME_KEY: &str = "storage_gb";
const TIME_KEY: &str = "duration_days";

fn plan_int(value: Option<&Value>) -> Option<i64> {
    match value {
        Some(value) if truthy(value) => py_int(value),
        _ => Some(0),
    }
}

fn plan_float(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(value) if truthy(value) => number_of(value),
        _ => Some(0.0),
    }
}

fn normalize_plan(raw: &Value, value_key: &str) -> Option<Map<String, Value>> {
    let raw = raw.as_object()?;
    let id = plan_int(raw.get("id"))?;
    let price = plan_int(raw.get("price"))?;
    let value = if value_key == VOLUME_KEY {
        let storage = plan_float(raw.get(value_key))?;
        if storage <= 0.0 {
            return None;
        }
        int_or_float(storage)
    } else {
        let days = plan_int(raw.get(value_key))?;
        if days <= 0 {
            return None;
        }
        json!(days)
    };
    if id <= 0 || price < 0 {
        return None;
    }
    let mut plan = Map::new();
    plan.insert("id".into(), json!(id));
    plan.insert(value_key.into(), value);
    plan.insert("price".into(), json!(price));
    if let Some(text) = raw.get("display_button_text").filter(|v| truthy(v)) {
        plan.insert("display_button_text".into(), text.clone());
    }
    if let Some(style) = raw.get("button_style") {
        plan.insert("button_style".into(), style.clone());
    }
    if let Some(icon) = raw.get("button_icon").filter(|v| truthy(v)) {
        plan.insert("button_icon".into(), icon.clone());
    }
    Some(plan)
}

fn compact_plan(plan: &Map<String, Value>, value_key: &str) -> Value {
    let mut stored = Map::new();
    for key in ["id", value_key, "price"] {
        stored.insert(key.into(), plan.get(key).cloned().unwrap_or(Value::Null));
    }
    if let Some(text) = plan.get("display_button_text").filter(|v| truthy(v)) {
        stored.insert("display_button_text".into(), text.clone());
    }
    if let Some(style) = plan.get("button_style") {
        stored.insert("button_style".into(), style.clone());
    }
    if let Some(icon) = plan.get("button_icon").filter(|v| truthy(v)) {
        stored.insert("button_icon".into(), icon.clone());
    }
    Value::Object(stored)
}

fn plan_sort_value(plan: &Value, value_key: &str) -> f64 {
    plan.get(value_key).and_then(number_of).unwrap_or(0.0)
}

fn plan_id(plan: &Map<String, Value>) -> i64 {
    plan.get("id").and_then(py_int).unwrap_or(0)
}

fn list_key(value_key: &str) -> &'static str {
    if value_key == VOLUME_KEY {
        "volume_plans"
    } else {
        "time_plans"
    }
}

fn normalized_list(namespace: &Map<String, Value>, value_key: &str) -> Vec<Map<String, Value>> {
    match namespace.get(list_key(value_key)) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| normalize_plan(item, value_key))
            .collect(),
        _ => Vec::new(),
    }
}

fn compact_service_upgrade(namespace: &Map<String, Value>) -> Option<Map<String, Value>> {
    let mut compact = Map::new();
    for value_key in [VOLUME_KEY, TIME_KEY] {
        let mut plans: Vec<Value> = normalized_list(namespace, value_key)
            .iter()
            .map(|plan| compact_plan(plan, value_key))
            .collect();
        if plans.is_empty() {
            continue;
        }
        plans.sort_by(|a, b| plan_sort_value(a, value_key).total_cmp(&plan_sort_value(b, value_key)));
        compact.insert(list_key(value_key).into(), Value::Array(plans));
    }
    (!compact.is_empty()).then_some(compact)
}

fn is_empty_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Object(map) => map.is_empty(),
        Value::Array(items) => items.is_empty(),
        _ => false,
    }
}

pub fn compact_feature_settings(settings: &Map<String, Value>) -> Map<String, Value> {
    let mut compact = Map::new();
    for (key, value) in settings {
        let object = value.as_object();
        match (key.as_str(), object) {
            (FEATURE_SERVICE_UPGRADE, Some(map)) => {
                if let Some(namespace) = compact_service_upgrade(map) {
                    compact.insert(key.clone(), Value::Object(namespace));
                }
            }
            (FEATURE_SALES, Some(map)) => {
                let sales = present_flags(map, &DEFAULT_FEATURE_SALES);
                if sales != defaults_map(&DEFAULT_FEATURE_SALES) {
                    compact.insert(key.clone(), Value::Object(sales));
                }
            }
            (FEATURE_RESELLER_BUTTONS, Some(map)) => {
                let buttons = present_flags(map, &DEFAULT_RESELLER_BUTTON_SETTINGS);
                if buttons != defaults_map(&DEFAULT_RESELLER_BUTTON_SETTINGS) {
                    compact.insert(key.clone(), Value::Object(buttons));
                }
            }
            (FEATURE_CUSTOM_BUY, Some(map)) => {
                if let Some(custom) = compact_custom_buy(map) {
                    compact.insert(key.clone(), Value::Object(custom));
                }
            }
            (FEATURE_RESELLER_CAPACITY, Some(map)) => {
                if let Some(capacity) = compact_reseller_capacity(map) {
                    compact.insert(key.clone(), Value::Object(capacity));
                }
            }
            _ => {
                if !is_empty_value(value) {
                    compact.insert(key.clone(), value.clone());
                }
            }
        }
    }
    compact
}

fn add_plan(feature: &mut Map<String, Value>, value_key: &str, value: Value, price: i64) {
    let mut namespace = match feature.get(FEATURE_SERVICE_UPGRADE) {
        Some(Value::Object(namespace)) => namespace.clone(),
        _ => Map::new(),
    };
    let mut plans = normalized_list(&namespace, value_key);
    let next_id = plans.iter().map(plan_id).max().map_or(1, |max| max + 1);
    let mut plan = Map::new();
    plan.insert("id".into(), json!(next_id));
    plan.insert(value_key.into(), value);
    plan.insert("price".into(), json!(price));
    plans.push(plan);
    namespace.insert(
        list_key(value_key).into(),
        Value::Array(plans.iter().map(|plan| compact_plan(plan, value_key)).collect()),
    );
    feature.insert(FEATURE_SERVICE_UPGRADE.into(), Value::Object(namespace));
}

pub fn add_volume_plan_to_feature_settings(feature: &mut Map<String, Value>, storage_gb: f64, price: i64) {
    add_plan(feature, VOLUME_KEY, int_or_float(storage_gb), price);
}

pub fn add_time_plan_to_feature_settings(feature: &mut Map<String, Value>, duration_days: i64, price: i64) {
    add_plan(feature, TIME_KEY, json!(duration_days), price);
}

#[derive(Debug, Clone, Default)]
pub struct PlanUpdate {
    pub value: Option<Value>,
    pub price: Option<i64>,
    pub display_button_text: Option<String>,
    pub button_style: Option<String>,
    pub set_button_style: bool,
    pub button_icon: Option<i64>,
    pub clear_button_icon: bool,
    pub reset_display: bool,
}

fn drop_empty_namespace(feature: &mut Map<String, Value>) {
    let empty = feature
        .get(FEATURE_SERVICE_UPGRADE)
        .and_then(Value::as_object)
        .is_some_and(|namespace| {
            !namespace.get("volume_plans").is_some_and(truthy)
                && !namespace.get("time_plans").is_some_and(truthy)
        });
    if empty {
        feature.remove(FEATURE_SERVICE_UPGRADE);
    }
}

fn update_plan(
    feature: &mut Map<String, Value>,
    value_key: &str,
    target_id: i64,
    update: PlanUpdate,
) -> bool {
    let Some(namespace) = feature
        .get_mut(FEATURE_SERVICE_UPGRADE)
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    let mut updated = false;
    let mut new_plans = Vec::new();
    for mut plan in normalized_list(namespace, value_key) {
        if plan_id(&plan) != target_id {
            new_plans.push(plan);
            continue;
        }
        if let Some(value) = update.value.clone() {
            plan.insert(value_key.into(), value);
        }
        if let Some(price) = update.price {
            plan.insert("price".into(), json!(price));
        }
        if update.reset_display {
            plan.remove("display_button_text");
            plan.remove("button_style");
            plan.remove("button_icon");
        } else {
            if let Some(text) = &update.display_button_text {
                if text.is_empty() {
                    plan.remove("display_button_text");
                } else {
                    plan.insert("display_button_text".into(), json!(text));
                }
            }
            if update.set_button_style {
                plan.insert(
                    "button_style".into(),
                    update.button_style.clone().map_or(Value::Null, Value::String),
                );
            }
            if update.clear_button_icon {
                plan.remove("button_icon");
            } else if let Some(icon) = update.button_icon {
                plan.insert("button_icon".into(), json!(icon));
            }
        }
        updated = true;
        new_plans.push(plan);
    }
    if !updated {
        return false;
    }
    if new_plans.is_empty() {
        namespace.remove(list_key(value_key));
    } else {
        namespace.insert(
            list_key(value_key).into(),
            Value::Array(
                new_plans
                    .iter()
                    .map(|plan| compact_plan(plan, value_key))
                    .collect(),
            ),
        );
    }
    drop_empty_namespace(feature);
    true
}

pub fn update_volume_plan_in_feature_settings(
    feature: &mut Map<String, Value>,
    plan_id: i64,
    mut update: PlanUpdate,
) -> bool {
    if let Some(value) = update.value.take() {
        update.value = Some(number_of(&value).map_or(value, int_or_float));
    }
    update_plan(feature, VOLUME_KEY, plan_id, update)
}

pub fn update_time_plan_in_feature_settings(
    feature: &mut Map<String, Value>,
    plan_id: i64,
    update: PlanUpdate,
) -> bool {
    update_plan(feature, TIME_KEY, plan_id, update)
}

fn delete_plan(feature: &mut Map<String, Value>, value_key: &str, target_id: i64) -> bool {
    let Some(namespace) = feature
        .get_mut(FEATURE_SERVICE_UPGRADE)
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    let before = match namespace.get(list_key(value_key)) {
        Some(Value::Array(items)) => items.len(),
        _ => 0,
    };
    let remaining: Vec<Value> = normalized_list(namespace, value_key)
        .iter()
        .filter(|plan| plan_id(plan) != target_id)
        .map(|plan| compact_plan(plan, value_key))
        .collect();
    if remaining.len() >= before {
        return false;
    }
    if remaining.is_empty() {
        namespace.remove(list_key(value_key));
    } else {
        namespace.insert(list_key(value_key).into(), Value::Array(remaining));
    }
    drop_empty_namespace(feature);
    true
}

pub fn delete_volume_plan_from_feature_settings(feature: &mut Map<String, Value>, plan_id: i64) -> bool {
    delete_plan(feature, VOLUME_KEY, plan_id)
}

pub fn delete_time_plan_from_feature_settings(feature: &mut Map<String, Value>, plan_id: i64) -> bool {
    delete_plan(feature, TIME_KEY, plan_id)
}

pub fn validate_node_prefix(prefix: &str) -> Option<String> {
    if prefix.is_empty() {
        return Some(tr("errors.node_prefix_empty", &[]));
    }
    if prefix.contains(',') || prefix.contains('\n') {
        return Some(tr("errors.node_prefix_separator", &[]));
    }
    if prefix.chars().count() > NODE_PREFIX_MAX_LENGTH {
        return Some(tr(
            "errors.node_prefix_too_long",
            &[("max", &NODE_PREFIX_MAX_LENGTH)],
        ));
    }
    None
}

pub fn panel_single_config_link_indexes(panel: &Panels) -> String {
    match subscription_settings(panel).get("single_config_link_indexes") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => py_str(other),
    }
}

pub fn summarize_single_config_link_selection(selection: &str) -> String {
    let trimmed = selection.trim();
    if trimmed.is_empty() {
        return tr("common.inactive", &[]);
    }
    let word = trimmed.to_lowercase();
    if ["*", "all"].contains(&word.as_str()) || is_text("panel_options.config_links_all_word", &word) {
        return tr("panel_options.config_links_all", &[]);
    }
    trimmed.to_string()
}

pub fn plain_location(text: &str) -> String {
    match pgb_telegram::format::custom::parse(text) {
        Ok((plain, _)) => plain.trim().to_string(),
        Err(_) => text.to_string(),
    }
}

pub fn validate_locations_text(text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return Some(tr("panel_options.locations_text_empty", &[]));
    }
    if text.chars().count() > LOCATIONS_TEXT_MAX_LENGTH {
        return Some(tr(
            "panel_options.locations_text_too_long",
            &[("limit", &LOCATIONS_TEXT_MAX_LENGTH)],
        ));
    }
    None
}

pub fn parse_locations_value(raw: Option<&Value>) -> Vec<String> {
    let parts: Vec<String> = match raw {
        Some(Value::String(text)) => text
            .replace(['\u{060c}', ','], "\n")
            .split('\n')
            .map(str::to_string)
            .collect(),
        Some(Value::Array(items)) => items.iter().map(py_str).collect(),
        _ => return Vec::new(),
    };
    let mut result: Vec<String> = Vec::new();
    for part in parts {
        let joined = part.split_whitespace().collect::<Vec<_>>().join(" ");
        let item: String = joined.chars().take(LOCATION_MAX_LENGTH).collect();
        let item = item.trim().to_string();
        if !item.is_empty() && !result.contains(&item) {
            result.push(item);
        }
        if result.len() >= LOCATIONS_MAX_ITEMS {
            break;
        }
    }
    result
}

pub async fn get_manual_locations_text(ctx: &Ctx, panel: &Panels) -> String {
    let key = bot_texts::panel_locations_text_key(panel.code);
    if let Some(text) = bot_texts::get_text(&ctx.app.db, &key, Some(LOCATIONS_TEXT_LANG)).await {
        return text;
    }
    parse_locations_value(subscription_settings(panel).get("locations")).join("\n")
}

pub async fn save_manual_locations_text(ctx: &Ctx, panel_code: i64, text: &str) -> bool {
    let key = bot_texts::panel_locations_text_key(panel_code);
    if text.trim().is_empty() {
        bot_texts::delete_text(&ctx.app.db, &key, Some(LOCATIONS_TEXT_LANG)).await;
        return true;
    }
    bot_texts::set_text(
        &ctx.app.db,
        &key,
        text.trim(),
        Some(LOCATIONS_TEXT_LANG),
        None,
        None,
    )
    .await
}
