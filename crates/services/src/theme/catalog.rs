use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use pgb_core::I18n;
use pgb_core::i18n::DEFAULT_LANGUAGE;
use pgb_domain::models::KeyboardButton;
use pgb_domain::texts::{BOT_TEXTS_NAMESPACE, keyboard_button_defaults};
pub use pgb_domain::texts::{glass_text, unglass_text};
use serde_json::{Map, Value};

const TEXT_CATALOG_JSON: &str = include_str!("data/text_catalog.json");
const KEYBOARD_REGISTRY_JSON: &str = include_str!("data/keyboard_registry.json");
const LEGACY_APPS_JSON: &str = include_str!("data/legacy_apps.json");

pub const STYLE_OPTIONS: [&str; 6] = ["", "primary", "success", "danger", "glass", "none"];
pub const OTHER_SECTION: &str = "other";
pub const SECTION_PREFIXES: [(&str, &str); 6] = [
    ("bt.menu_", "main_menu"),
    ("in.ms.", "my_services"),
    ("in.balance.", "balance"),
    ("in.buy.", "buy"),
    ("in.rs.", "reseller"),
    ("in.brs.", "bot_reseller"),
];

pub const DEFAULT_HOME_LAYOUT: [&[&str]; 8] = [
    &["bt.menu_miniapp"],
    &["bt.menu_get_trial"],
    &["bt.menu_my_services", "bt.menu_buy_service"],
    &["bt.menu_my_resellers", "bt.menu_buy_reseller"],
    &["bt.menu_profile", "bt.menu_add_balance"],
    &["bt.menu_support", "bt.menu_uptime", "bt.menu_help"],
    &["bt.menu_advanced_settings"],
    &["bt.menu_admin_panel"],
];

pub const GLASS_STYLE: &str = "glass";

#[derive(Debug, Clone)]
pub struct TextSection {
    pub key: String,
    pub name: Option<String>,
    pub icon: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TextDefinition {
    pub key: String,
    pub title: Option<String>,
    pub placeholders: Map<String, Value>,
}

#[derive(Debug, Clone)]
pub struct CatalogEntry {
    pub title: String,
    pub section: String,
    pub placeholders: Map<String, Value>,
}

struct TextCatalog {
    sections: Vec<TextSection>,
    config: Vec<(String, Vec<TextDefinition>)>,
    keys: Vec<String>,
    entries: HashMap<String, CatalogEntry>,
}

fn text_data() -> &'static TextCatalog {
    static DATA: OnceLock<TextCatalog> = OnceLock::new();
    DATA.get_or_init(|| {
        let raw: Value = serde_json::from_str(TEXT_CATALOG_JSON).unwrap_or_default();
        let sections = raw["sections"]
            .as_object()
            .map(|map| {
                map.iter()
                    .map(|(key, meta)| TextSection {
                        key: key.clone(),
                        name: meta.get("name").and_then(Value::as_str).map(str::to_string),
                        icon: meta.get("icon").and_then(Value::as_str).map(str::to_string),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut config = Vec::new();
        let mut keys: Vec<String> = Vec::new();
        let mut entries: HashMap<String, CatalogEntry> = HashMap::new();
        if let Some(map) = raw["keys"].as_object() {
            for (section, items) in map {
                let mut defs = Vec::new();
                for item in items.as_array().into_iter().flatten() {
                    let key = item["key"].as_str().unwrap_or_default().to_string();
                    let title = item
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|t| !t.is_empty())
                        .map(str::to_string);
                    let placeholders = item
                        .get("placeholders")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    if !entries.contains_key(&key) {
                        keys.push(key.clone());
                    }
                    entries.insert(
                        key.clone(),
                        CatalogEntry {
                            title: title.clone().unwrap_or_else(|| key.clone()),
                            section: section.clone(),
                            placeholders: placeholders.clone(),
                        },
                    );
                    defs.push(TextDefinition {
                        key,
                        title,
                        placeholders,
                    });
                }
                config.push((section.clone(), defs));
            }
        }
        TextCatalog {
            sections,
            config,
            keys,
            entries,
        }
    })
}

pub fn text_sections() -> &'static [TextSection] {
    &text_data().sections
}

pub fn text_keys_config(section: &str) -> &'static [TextDefinition] {
    text_data()
        .config
        .iter()
        .find(|(name, _)| name == section)
        .map_or(&[], |(_, defs)| defs.as_slice())
}

pub fn catalog_keys() -> &'static [String] {
    &text_data().keys
}

pub fn catalog_entry(key: &str) -> Option<&'static CatalogEntry> {
    text_data().entries.get(key)
}

pub fn default_text<'a>(i18n: &'a I18n, key: &str, lang: Option<&str>) -> Option<&'a str> {
    i18n.lookup(&format!("{BOT_TEXTS_NAMESPACE}.{key}"), lang)
}

struct KeyboardRegistry {
    titles: Vec<(String, String)>,
    title_index: HashMap<String, usize>,
    default_styles: HashMap<String, (Option<String>, Option<i64>)>,
}

fn registry() -> &'static KeyboardRegistry {
    static DATA: OnceLock<KeyboardRegistry> = OnceLock::new();
    DATA.get_or_init(|| {
        let raw: Value = serde_json::from_str(KEYBOARD_REGISTRY_JSON).unwrap_or_default();
        let titles: Vec<(String, String)> = raw["titles"]
            .as_object()
            .map(|map| {
                map.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let title_index = titles
            .iter()
            .enumerate()
            .map(|(index, (key, _))| (key.clone(), index))
            .collect();
        let default_styles = raw["default_styles"]
            .as_object()
            .map(|map| {
                map.iter()
                    .map(|(k, v)| {
                        let style = v.get(0).and_then(Value::as_str).map(str::to_string);
                        let icon = v.get(1).and_then(Value::as_i64);
                        (k.clone(), (style, icon))
                    })
                    .collect()
            })
            .unwrap_or_default();
        KeyboardRegistry {
            titles,
            title_index,
            default_styles,
        }
    })
}

pub fn button_title(key: &str) -> Option<&'static str> {
    let data = registry();
    data.title_index
        .get(key)
        .map(|index| data.titles[*index].1.as_str())
}

pub fn button_title_keys() -> impl Iterator<Item = &'static str> {
    registry().titles.iter().map(|(key, _)| key.as_str())
}

pub fn button_default_style(key: &str) -> (Option<&'static str>, Option<i64>) {
    registry()
        .default_styles
        .get(key)
        .map_or((None, None), |(style, icon)| (style.as_deref(), *icon))
}

pub fn button_defaults(i18n: &I18n) -> &'static HashMap<String, String> {
    static DATA: OnceLock<HashMap<String, String>> = OnceLock::new();
    DATA.get_or_init(|| keyboard_button_defaults(i18n, DEFAULT_LANGUAGE))
}

pub fn home_button_keys() -> impl Iterator<Item = &'static str> {
    DEFAULT_HOME_LAYOUT.iter().flat_map(|row| row.iter().copied())
}

pub fn is_home_key(key: &str) -> bool {
    home_button_keys().any(|home| home == key)
}

pub fn known_button_keys(i18n: &I18n) -> HashSet<String> {
    let mut keys: HashSet<String> = button_title_keys().map(str::to_string).collect();
    keys.extend(button_defaults(i18n).keys().cloned());
    keys.extend(home_button_keys().map(str::to_string));
    keys
}

pub fn button_section(key: &str) -> &'static str {
    SECTION_PREFIXES
        .iter()
        .find(|(prefix, _)| key.starts_with(prefix))
        .map_or(OTHER_SECTION, |(_, slug)| slug)
}

pub fn section_slugs() -> Vec<String> {
    let mut slugs: Vec<String> = Vec::new();
    for slug in SECTION_PREFIXES
        .iter()
        .map(|(_, slug)| *slug)
        .chain([OTHER_SECTION])
    {
        if !slugs.iter().any(|s| s == slug) {
            slugs.push(slug.to_string());
        }
    }
    slugs
}

pub fn current_home_layout(placement: &[(String, (i64, i64))]) -> Vec<Vec<String>> {
    if placement.is_empty() {
        return DEFAULT_HOME_LAYOUT
            .iter()
            .map(|row| row.iter().map(|key| key.to_string()).collect())
            .collect();
    }
    let mut rows: Vec<(i64, Vec<(i64, String)>)> = Vec::new();
    for (key, (row_index, order)) in placement {
        match rows.iter_mut().find(|(index, _)| index == row_index) {
            Some((_, items)) => items.push((*order, key.clone())),
            None => rows.push((*row_index, vec![(*order, key.clone())])),
        }
    }
    rows.sort_by_key(|(index, _)| *index);
    let mut layout: Vec<Vec<String>> = rows
        .into_iter()
        .map(|(_, mut items)| {
            items.sort();
            items.into_iter().map(|(_, key)| key).collect()
        })
        .collect();
    let seen: HashSet<String> = layout.iter().flatten().cloned().collect();
    for key in home_button_keys() {
        if !seen.contains(key) {
            layout.push(vec![key.to_string()]);
        }
    }
    layout
}

pub fn placement_of<'a>(rows: impl IntoIterator<Item = &'a KeyboardButton>) -> Vec<(String, (i64, i64))> {
    rows.into_iter()
        .filter_map(|row| {
            row.sort_row
                .map(|sort_row| (row.button_key.clone(), (sort_row, row.sort_order.unwrap_or(0))))
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct LegacyApp {
    pub key: String,
    pub display_name: Option<String>,
    pub repo_owner: String,
    pub repo_name: String,
    pub categories: Value,
    pub default_file: Option<String>,
}

pub fn legacy_apps() -> &'static [LegacyApp] {
    static DATA: OnceLock<Vec<LegacyApp>> = OnceLock::new();
    DATA.get_or_init(|| {
        let raw: Map<String, Value> = serde_json::from_str(LEGACY_APPS_JSON).unwrap_or_default();
        raw.into_iter()
            .map(|(key, app)| LegacyApp {
                display_name: app
                    .get("display_name")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                repo_owner: app["repo_owner"].as_str().unwrap_or_default().to_string(),
                repo_name: app["repo_name"].as_str().unwrap_or_default().to_string(),
                categories: app
                    .get("categories")
                    .cloned()
                    .unwrap_or_else(|| Value::Object(Map::new())),
                default_file: app
                    .get("default_file")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                key,
            })
            .collect()
    })
}

pub fn legacy_app_start_params() -> &'static [(String, String)] {
    static DATA: OnceLock<Vec<(String, String)>> = OnceLock::new();
    DATA.get_or_init(|| {
        let raw: Map<String, Value> = serde_json::from_str(LEGACY_APPS_JSON).unwrap_or_default();
        raw.into_iter()
            .filter_map(|(key, app)| {
                let param = app.get("start_param").and_then(Value::as_str)?;
                (!param.is_empty()).then(|| (key, param.to_string()))
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_files_are_read() {
        assert!(!text_data().sections.is_empty());
        assert!(!text_data().keys.is_empty());
        assert!(!registry().titles.is_empty());
        assert!(!registry().default_styles.is_empty());
        assert!(!legacy_apps().is_empty());
        assert!(!legacy_app_start_params().is_empty());
    }
}
