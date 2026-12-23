use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::{Map, Value};

use crate::db::json_truthy;
use crate::models::Settings;

pub const SECTION_COLUMNS: [&str; 5] = [
    "core_settings",
    "payment_settings",
    "purchase_settings",
    "service_tools_settings",
    "reseller_settings",
];

const DEFAULTS_JSON: &str = include_str!("../data/settings_defaults.json");

struct Defaults {
    sections: Map<String, Value>,
    key_to_section: HashMap<String, &'static str>,
}

fn defaults() -> &'static Defaults {
    static DEFAULTS: OnceLock<Defaults> = OnceLock::new();
    DEFAULTS.get_or_init(|| {
        let sections: Map<String, Value> =
            serde_json::from_str(DEFAULTS_JSON).expect("embedded settings defaults are valid");
        let mut key_to_section = HashMap::new();
        for column in SECTION_COLUMNS {
            if let Some(Value::Object(keys)) = sections.get(column) {
                for key in keys.keys() {
                    key_to_section.insert(key.clone(), column);
                }
            }
        }
        Defaults {
            sections,
            key_to_section,
        }
    })
}

pub fn section_defaults(column: &str) -> Map<String, Value> {
    match defaults().sections.get(column) {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    }
}

pub fn default_settings_sections() -> Vec<(&'static str, Map<String, Value>)> {
    SECTION_COLUMNS
        .iter()
        .map(|column| (*column, section_defaults(column)))
        .collect()
}

pub fn section_for_key(key: &str) -> Option<&'static str> {
    defaults().key_to_section.get(key).copied()
}

pub fn merge_section(raw: Option<&Value>, column: &str) -> Map<String, Value> {
    let mut merged = section_defaults(column);
    if let Some(Value::Object(stored)) = raw {
        for (key, value) in stored {
            merged.insert(key.clone(), value.clone());
        }
    }
    merged
}

fn section_value<'a>(settings: &'a Settings, column: &str) -> Option<&'a Value> {
    Some(match column {
        "core_settings" => &settings.core_settings,
        "payment_settings" => &settings.payment_settings,
        "purchase_settings" => &settings.purchase_settings,
        "service_tools_settings" => &settings.service_tools_settings,
        "reseller_settings" => &settings.reseller_settings,
        _ => return None,
    })
}

impl Settings {
    pub fn section(&self, column: &str) -> Option<&Value> {
        section_value(self, column)
    }

    pub fn get(&self, key: &str) -> Option<Value> {
        let column = section_for_key(key)?;
        if let Some(Value::Object(section)) = section_value(self, column)
            && let Some(value) = section.get(key)
        {
            return Some(value.clone());
        }
        defaults()
            .sections
            .get(column)
            .and_then(|section| section.get(key))
            .cloned()
    }

    pub fn flag(&self, key: &str) -> bool {
        self.get(key).is_some_and(|value| json_truthy(&value))
    }

    pub fn get_i64(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            Value::Number(number) => number
                .as_i64()
                .or_else(|| number.as_f64().map(|float| float.trunc() as i64)),
            Value::Bool(flag) => Some(i64::from(flag)),
            Value::String(text) => text.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn get_f64(&self, key: &str) -> Option<f64> {
        match self.get(key)? {
            Value::Number(number) => number.as_f64(),
            Value::Bool(flag) => Some(f64::from(u8::from(flag))),
            Value::String(text) => text.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn get_str(&self, key: &str) -> Option<String> {
        match self.get(key)? {
            Value::String(text) => Some(text),
            _ => None,
        }
    }
}

pub fn resolve_settings_update(
    current: Option<&Settings>,
    updates: &[(&str, Value)],
) -> Vec<(&'static str, Value)> {
    let mut buffers: Vec<(&'static str, Map<String, Value>)> = SECTION_COLUMNS
        .iter()
        .map(|column| {
            let raw = current.and_then(|settings| section_value(settings, column));
            (*column, merge_section(raw, column))
        })
        .collect();
    let mut touched: Vec<&'static str> = Vec::new();
    let mut direct: Vec<(&'static str, Value)> = Vec::new();
    let touch = |column: &'static str, touched: &mut Vec<&'static str>| {
        if !touched.contains(&column) {
            touched.push(column);
        }
    };
    for (key, value) in updates {
        if let Some(column) = SECTION_COLUMNS.iter().find(|column| *column == key) {
            touch(column, &mut touched);
            match value {
                Value::Object(_) => {
                    if let Some(buffer) = buffers.iter_mut().find(|(c, _)| c == column) {
                        buffer.1 = merge_section(Some(value), column);
                    }
                }
                other => {
                    direct.retain(|(c, _)| c != column);
                    direct.push((column, other.clone()));
                }
            }
            continue;
        }
        let Some(column) = section_for_key(key) else {
            continue;
        };
        if let Some(buffer) = buffers.iter_mut().find(|(c, _)| *c == column) {
            buffer.1.insert(key.to_string(), value.clone());
        }
        touch(column, &mut touched);
    }
    for column in touched {
        if direct.iter().any(|(c, _)| *c == column) {
            continue;
        }
        if let Some((_, buffer)) = buffers.iter().find(|(c, _)| *c == column) {
            direct.push((column, Value::Object(buffer.clone())));
        }
    }
    direct
}
