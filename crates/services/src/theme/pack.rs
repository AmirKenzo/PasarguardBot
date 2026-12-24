use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use pgb_core::encoding::py_json_dumps;
use pgb_core::i18n::{DEFAULT_LANGUAGE, fa, language_code, languages, tr};
use pgb_core::{APP_VERSION, I18n};
use pgb_domain::db::{self, DbResult, SqlValue, json_truthy, quote};
use pgb_domain::models::{BotText, KeyboardButton, ThemePack, ThemePackImport};
use pgb_domain::pyfmt::{float_repr, py_slice, py_strip};
use pgb_domain::repo::keyboards::invalidate_keyboard_button_cache;
use pgb_domain::texts::invalidate_bot_text_cache;
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::AnyConnection;

use super::catalog::{
    GLASS_STYLE, OTHER_SECTION, SECTION_PREFIXES, STYLE_OPTIONS, button_defaults, button_section,
    button_title, catalog_entry, catalog_keys, current_home_layout, default_text, glass_text,
    home_button_keys, is_home_key, known_button_keys, placement_of, text_sections, unglass_text,
};
use super::json::{dumps_pretty, dumps_unicode, file_slug, now_ts};
use super::scan::{has_html_tag, html_is_broken, placeholders_of, sensitive_hints};
use crate::Ctx;

pub const PACK_FORMAT: &str = "kenzo-theme-pack";
pub const PACK_VERSION: i64 = 1;
pub const SOURCE_BOT: &str = "pasarguard";
const PACK_FILE_SUFFIX: &str = ".kenzopack.json";

const MAX_PACK_BYTES: usize = 1_000_000;
const MAX_ENTRIES: usize = 1000;
const MAX_NAME_LENGTH: usize = 100;
const MAX_TEXT_LENGTH: usize = 8192;
const MAX_BUTTON_TEXT_LENGTH: usize = 100;
const KEEP_IMPORTS: usize = 10;
pub const MAX_LIBRARY_PACKS: usize = 50;
const DEFAULT_PACK_NAME: &str = "Theme pack";

const PRIVATE_TEXT_PREFIX: &str = "panel_locations_";
const OTHER_TEXT_SECTION: &str = "other";

pub const KIND_TEXT: &str = "text";
pub const KIND_BUTTON: &str = "button";
pub const KIND_LAYOUT: &str = "layout";
const LAYOUT_ID: &str = "layout";

pub const STATUS_NEW: &str = "new";
pub const STATUS_CHANGED: &str = "changed";
pub const STATUS_SAME: &str = "same";
pub const STATUS_INVALID: &str = "invalid";
pub const STATUS_UNKNOWN: &str = "unknown";

pub const MODE_MERGE: &str = "merge";
pub const MODE_REPLACE: &str = "replace";
pub const APPLY_MODES: [&str; 2] = [MODE_MERGE, MODE_REPLACE];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct PackError(pub &'static str);

#[derive(Debug, thiserror::Error)]
pub enum ThemePackError {
    #[error(transparent)]
    Pack(#[from] PackError),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

fn is_private_text(key: &str) -> bool {
    key.starts_with(PRIVATE_TEXT_PREFIX)
}

fn pack_styles() -> impl Iterator<Item = &'static str> {
    STYLE_OPTIONS.into_iter().filter(|style| !style.is_empty())
}

pub fn button_customized(i18n: &I18n, row: Option<&KeyboardButton>) -> bool {
    let Some(row) = row else {
        return false;
    };
    let text = unglass_text(&row.button_text);
    let default = button_defaults(i18n).get(&row.button_key);
    let custom_text = !text.is_empty() && default.is_none_or(|d| *d != row.button_text);
    custom_text
        || row.button_text_en.as_deref().is_some_and(|text| !text.is_empty())
        || row.button_style.is_some()
        || row.button_icon.is_some()
}

fn allowed_placeholders(i18n: &I18n, key: &str) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = catalog_entry(key)
        .map(|entry| entry.placeholders.keys().cloned().collect())
        .unwrap_or_default();
    for lang in languages() {
        names.extend(placeholders_of(default_text(i18n, key, Some(lang.code))));
    }
    names
}

fn uses_html(i18n: &I18n, key: &str) -> bool {
    languages()
        .iter()
        .any(|lang| default_text(i18n, key, Some(lang.code)).is_some_and(has_html_tag))
}

fn check_text(i18n: &I18n, key: &str, value: &str) -> (Vec<String>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut errors = Vec::new();
    if py_strip(value).is_empty() {
        errors.push("empty".to_string());
    }
    if value.chars().count() > MAX_TEXT_LENGTH {
        errors.push("too_long".to_string());
    }
    let allowed = allowed_placeholders(i18n, key);
    let found = placeholders_of(Some(value));
    // The bot fills most texts with str.format, so an unknown placeholder would crash the handler.
    if found.difference(&allowed).next().is_some() {
        errors.push("unknown_placeholders".to_string());
    }
    if allowed.difference(&found).next().is_some() {
        warnings.push("missing_placeholders".to_string());
    }
    if uses_html(i18n, key) && html_is_broken(value) {
        errors.push("broken_html".to_string());
    }
    warnings.extend(
        sensitive_hints(Some(value))
            .into_iter()
            .map(|code| format!("sensitive_{code}")),
    );
    (warnings, errors)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum ItemData {
    #[default]
    Empty,
    Text(String),
    Button {
        text: Option<String>,
        text_en: Option<String>,
        style: Option<String>,
        icon: Option<i64>,
    },
    Layout {
        rows: Vec<Vec<String>>,
        hidden: Vec<String>,
    },
}

impl ItemData {
    fn is_empty(&self) -> bool {
        matches!(
            self,
            Self::Empty
                | Self::Button {
                    text: None,
                    text_en: None,
                    style: None,
                    icon: None
                }
        )
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PackItem {
    pub id: String,
    pub kind: String,
    pub key: String,
    pub lang: Option<String>,
    pub title: String,
    pub section: String,
    pub status: String,
    pub current: Option<String>,
    pub incoming: Option<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    #[serde(skip)]
    pub data: ItemData,
}

impl PackItem {
    fn new(id: String, kind: &str, key: &str, lang: Option<String>, title: &str, section: &str) -> Self {
        Self {
            id,
            kind: kind.to_string(),
            key: key.to_string(),
            lang,
            title: title.to_string(),
            section: section.to_string(),
            status: STATUS_NEW.to_string(),
            current: None,
            incoming: None,
            warnings: Vec::new(),
            errors: Vec::new(),
            data: ItemData::Empty,
        }
    }

    fn invalid(&mut self, error: &str) {
        self.status = STATUS_INVALID.to_string();
        self.errors = vec![error.to_string()];
    }

    fn unusable(&self) -> bool {
        self.status == STATUS_INVALID || self.status == STATUS_UNKNOWN
    }
}

#[derive(Debug, Clone)]
pub struct ParsedPack {
    pub name: String,
    pub source: Map<String, Value>,
    pub items: Vec<PackItem>,
}

fn clean_str(value: Option<&Value>, limit: usize) -> String {
    let text = match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(flag)) => if *flag { "True" } else { "False" }.to_string(),
        Some(Value::Number(number)) if number.is_f64() => float_repr(number.as_f64().unwrap_or_default()),
        Some(Value::Number(number)) => number.to_string(),
        _ => return String::new(),
    };
    py_slice(py_strip(&text), limit).to_string()
}

fn py_len(value: &Value) -> usize {
    match value {
        Value::Object(map) => map.len(),
        Value::Array(items) => items.len(),
        Value::String(text) => text.chars().count(),
        _ => 0,
    }
}

fn key_text(raw: &str, limit: usize) -> String {
    py_slice(raw, limit).to_string()
}

pub fn parse_pack(i18n: &I18n, raw: &Value) -> Result<ParsedPack, PackError> {
    let Value::Object(map) = raw else {
        return Err(PackError("not_a_pack"));
    };
    if map.get("format").and_then(Value::as_str) != Some(PACK_FORMAT) {
        return Err(PackError("not_a_pack"));
    }
    let version: i128 = match map.get("version") {
        Some(Value::Bool(flag)) => i128::from(*flag),
        Some(Value::Number(number)) if number.is_i64() || number.is_u64() => number
            .as_i64()
            .map(i128::from)
            .or_else(|| number.as_u64().map(i128::from))
            .unwrap_or_default(),
        _ => return Err(PackError("not_a_pack")),
    };
    if version < 1 {
        return Err(PackError("not_a_pack"));
    }
    if version > i128::from(PACK_VERSION) {
        return Err(PackError("newer_version"));
    }
    if dumps_unicode(raw).len() > MAX_PACK_BYTES {
        return Err(PackError("too_large"));
    }

    let or_empty = |key: &str| -> Value {
        map.get(key)
            .filter(|value| json_truthy(value))
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()))
    };
    let (Value::Object(texts), Value::Object(buttons)) = (or_empty("texts"), or_empty("buttons")) else {
        return Err(PackError("not_a_pack"));
    };
    let layout = match map.get("layout") {
        None | Some(Value::Null) => None,
        Some(Value::Object(layout)) => Some(layout),
        Some(_) => return Err(PackError("not_a_pack")),
    };
    let entry_count: usize = texts
        .values()
        .map(|langs| match langs {
            Value::Object(langs) => langs.len(),
            _ => 1,
        })
        .sum::<usize>()
        + buttons.len();
    if entry_count > MAX_ENTRIES {
        return Err(PackError("too_many_entries"));
    }

    let empty = Map::new();
    let source = match map.get("source") {
        Some(Value::Object(source)) => source,
        _ => &empty,
    };
    let mut items = parse_texts(i18n, &texts);
    items.extend(parse_buttons(i18n, &buttons));
    if let Some(layout) = layout {
        items.push(parse_layout(layout));
    }
    if items.is_empty() {
        let webapp_only = matches!(map.get("webapp"), Some(Value::Object(_)));
        return Err(PackError(if webapp_only { "webapp_only" } else { "empty" }));
    }
    let created_at = match source.get("created_at") {
        Some(value @ Value::Bool(_)) => value.clone(),
        Some(Value::Number(number)) if !number.is_f64() => Value::Number(number.clone()),
        _ => Value::Null,
    };
    let mut clean_source = Map::new();
    clean_source.insert("bot".into(), Value::String(clean_str(source.get("bot"), 40)));
    clean_source.insert(
        "app_version".into(),
        Value::String(clean_str(source.get("app_version"), 40)),
    );
    clean_source.insert("created_at".into(), created_at);
    Ok(ParsedPack {
        name: clean_str(map.get("name"), MAX_NAME_LENGTH),
        source: clean_source,
        items,
    })
}

fn text_item_id(key: &str, lang: &str) -> String {
    format!("{KIND_TEXT}:{key}:{lang}")
}

fn parse_texts(i18n: &I18n, texts: &Map<String, Value>) -> Vec<PackItem> {
    let mut items = Vec::new();
    for (raw_key, langs) in texts {
        let key = key_text(raw_key, 100);
        let meta = catalog_entry(&key);
        let known = (meta.is_some() || default_text(i18n, &key, None).is_some()) && !is_private_text(&key);
        let title = meta.map_or(key.as_str(), |m| m.title.as_str()).to_string();
        let section = meta.map_or(OTHER_TEXT_SECTION, |m| m.section.as_str());
        let Value::Object(langs) = langs else {
            let mut item = PackItem::new(text_item_id(&key, "?"), KIND_TEXT, &key, None, &title, section);
            item.invalid("malformed");
            items.push(item);
            continue;
        };
        for (raw_lang, entry) in langs {
            let lang: String = py_slice(&py_strip(raw_lang).to_lowercase(), 10).to_string();
            let mut item = PackItem::new(
                text_item_id(&key, &lang),
                KIND_TEXT,
                &key,
                Some(lang.clone()),
                &title,
                section,
            );
            if !known {
                item.status = STATUS_UNKNOWN.to_string();
            } else if language_code(&lang) != Some(lang.as_str()) {
                item.invalid("unsupported_language");
            } else if let Some(value) = entry.get("value").and_then(Value::as_str) {
                item.incoming = Some(value.to_string());
                let (warnings, errors) = check_text(i18n, &key, value);
                item.warnings = warnings;
                item.errors = errors;
                item.data = ItemData::Text(value.to_string());
                if !item.errors.is_empty() {
                    item.status = STATUS_INVALID.to_string();
                }
            } else {
                item.invalid("malformed");
            }
            items.push(item);
        }
    }
    items
}

fn parse_label(item: &mut PackItem, raw: &Value) -> Option<String> {
    let Some(value) = raw
        .as_str()
        .filter(|value| !py_strip(&unglass_text(value)).is_empty())
    else {
        item.errors.push("empty".into());
        return None;
    };
    if unglass_text(value).chars().count() > MAX_BUTTON_TEXT_LENGTH {
        item.errors.push("too_long".into());
        return None;
    }
    item.warnings.extend(
        sensitive_hints(Some(value))
            .into_iter()
            .map(|code| format!("sensitive_{code}")),
    );
    Some(value.to_string())
}

fn labels_summary(text: Option<&str>, text_en: Option<&str>) -> Option<String> {
    let labels: Vec<&str> = [text, text_en]
        .into_iter()
        .flatten()
        .filter(|label| !label.is_empty())
        .collect();
    (!labels.is_empty()).then(|| labels.join("\n"))
}

fn parse_buttons(i18n: &I18n, buttons: &Map<String, Value>) -> Vec<PackItem> {
    let known = known_button_keys(i18n);
    let mut items = Vec::new();
    for (raw_key, entry) in buttons {
        let key = key_text(raw_key, 100);
        let mut item = PackItem::new(
            format!("{KIND_BUTTON}:{key}"),
            KIND_BUTTON,
            &key,
            None,
            button_title(&key).unwrap_or(&key),
            button_section(&key),
        );
        if !known.contains(&key) {
            item.status = STATUS_UNKNOWN.to_string();
            items.push(item);
            continue;
        }
        let entry = match entry {
            Value::Object(entry)
                if ["text", "text_en", "style", "icon"]
                    .iter()
                    .any(|k| entry.contains_key(*k)) =>
            {
                entry
            }
            _ => {
                item.invalid("malformed");
                items.push(item);
                continue;
            }
        };
        let (mut style, mut icon) = (None, None);
        let mut text = entry.get("text").and_then(|raw| parse_label(&mut item, raw));
        let text_en = entry
            .get("text_en")
            .and_then(|raw| parse_label(&mut item, raw))
            .map(|label| unglass_text(&label));
        if let Some(raw) = entry.get("style") {
            match raw.as_str().filter(|s| pack_styles().any(|p| p == *s)) {
                Some(value) => style = Some(value.to_string()),
                None => item.errors.push("bad_style".into()),
            }
        }
        if let Some(raw) = entry.get("icon") {
            let icon_text = match raw {
                Value::String(text) => text.clone(),
                Value::Number(number) if !number.is_f64() => number.to_string(),
                _ => String::new(),
            };
            let valid = (1..=19).contains(&icon_text.len()) && icon_text.chars().all(|c| c.is_ascii_digit());
            match icon_text.parse::<u64>().ok().filter(|v| valid && *v < 1 << 63) {
                Some(value) => {
                    icon = Some(value as i64);
                    item.warnings.push("premium_icon".into());
                }
                None => item.errors.push("bad_icon".into()),
            }
        }
        if let (Some(style), Some(value)) = (style.as_deref(), text.as_mut()) {
            let label = unglass_text(value);
            *value = if style == GLASS_STYLE {
                glass_text(&label)
            } else {
                label
            };
        }
        item.incoming = labels_summary(text.as_deref(), text_en.as_deref());
        item.data = ItemData::Button {
            text,
            text_en,
            style,
            icon,
        };
        if !item.errors.is_empty() {
            item.status = STATUS_INVALID.to_string();
        }
        items.push(item);
    }
    items
}

fn parse_layout(layout: &Map<String, Value>) -> PackItem {
    let mut item = PackItem::new(LAYOUT_ID.into(), KIND_LAYOUT, LAYOUT_ID, None, "", "");
    let hidden = layout
        .get("hidden")
        .filter(|value| json_truthy(value))
        .cloned()
        .unwrap_or(Value::Array(Vec::new()));
    let (Some(Value::Array(rows)), Value::Array(hidden)) = (layout.get("rows"), hidden) else {
        item.invalid("malformed");
        return item;
    };
    let mut placed: HashSet<String> = HashSet::new();
    let mut clean_rows: Vec<Vec<String>> = Vec::new();
    let mut dropped = false;
    for row in rows {
        let Value::Array(row) = row else {
            dropped = true;
            continue;
        };
        let mut keys = Vec::new();
        for key in row {
            match key.as_str() {
                Some(key) if is_home_key(key) && !placed.contains(key) => {
                    keys.push(key.to_string());
                    placed.insert(key.to_string());
                }
                _ => dropped = true,
            }
        }
        if !keys.is_empty() {
            clean_rows.push(keys);
        }
    }
    if clean_rows.is_empty() {
        item.invalid("empty");
        return item;
    }
    if dropped {
        item.warnings.push("unknown_buttons_dropped".into());
    }
    let hidden: Vec<String> = hidden
        .iter()
        .filter_map(Value::as_str)
        .filter(|key| placed.contains(*key))
        .map(str::to_string)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    item.incoming = Some(layout_summary(&clean_rows, &hidden));
    item.data = ItemData::Layout {
        rows: clean_rows,
        hidden,
    };
    item
}

fn layout_summary(rows: &[Vec<String>], hidden: &[String]) -> String {
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|key| {
                    let title = button_title(key).unwrap_or(key);
                    let mark = if hidden.contains(key) { " (hidden)" } else { "" };
                    format!("{title}{mark}")
                })
                .collect::<Vec<_>>()
                .join(" | ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

type TextState = HashMap<(String, String), BotText>;
type ButtonState = HashMap<String, KeyboardButton>;

async fn text_rows(
    ctx: &Ctx,
    conn: &mut AnyConnection,
    keys: Option<&BTreeSet<String>>,
) -> DbResult<Vec<BotText>> {
    let db = &ctx.app.db;
    match keys {
        None => db::fetch_models::<BotText>(db, conn, "", vec![]).await,
        Some(keys) => {
            let wanted: Vec<SqlValue> = if keys.is_empty() {
                vec!["".into()]
            } else {
                keys.iter().map(|key| key.as_str().into()).collect()
            };
            let tail = format!(
                "WHERE {} IN ({})",
                quote(db.dialect(), "key"),
                db::placeholders(wanted.len())
            );
            db::fetch_models::<BotText>(db, conn, &tail, wanted).await
        }
    }
}

async fn load_state(ctx: &Ctx, keys: Option<&BTreeSet<String>>) -> DbResult<(TextState, ButtonState)> {
    let db = &ctx.app.db;
    let mut conn = db.pool().acquire().await?;
    let texts = text_rows(ctx, &mut conn, keys)
        .await?
        .into_iter()
        .map(|row| ((row.key.clone(), row.lang.clone()), row))
        .collect();
    let buttons = db::fetch_models::<KeyboardButton>(db, &mut conn, "", vec![])
        .await?
        .into_iter()
        .map(|row| (row.button_key.clone(), row))
        .collect();
    Ok((texts, buttons))
}

fn current_layout(buttons: &ButtonState) -> (Vec<Vec<String>>, Vec<String>, bool) {
    let placement = placement_of(buttons.values());
    let mut hidden: Vec<String> = home_button_keys()
        .filter(|key| buttons.get(*key).is_some_and(|row| row.hidden))
        .map(str::to_string)
        .collect();
    hidden.sort();
    let customized = !placement.is_empty() || !hidden.is_empty();
    (current_home_layout(&placement), hidden, customized)
}

#[derive(Debug, Clone, Serialize)]
pub struct TextInfo {
    pub key: String,
    pub title: String,
    pub section: String,
    pub langs: Vec<String>,
    pub has_default: bool,
    pub hints: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ButtonInfo {
    pub key: String,
    pub title: String,
    pub section: String,
    pub customized: bool,
    pub has_icon: bool,
    pub hints: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SectionInfo {
    pub key: String,
    pub name: String,
    pub icon: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportInfo {
    pub id: i64,
    pub pack_name: String,
    pub pack_id: Option<i64>,
    pub mode: String,
    pub created_at: i64,
    pub restored: bool,
    pub summary: Map<String, Value>,
}

#[derive(Debug, Clone)]
pub struct Inventory {
    pub texts: Vec<TextInfo>,
    pub buttons: Vec<ButtonInfo>,
    pub text_sections: Vec<SectionInfo>,
    pub button_sections: Vec<String>,
    pub layout_customized: bool,
    pub last_import: Option<ImportInfo>,
}

pub async fn inventory(ctx: &Ctx) -> anyhow::Result<Inventory> {
    let i18n = &ctx.app.i18n;
    let (texts, buttons) = load_state(ctx, None).await?;
    let mut stored_by_key: HashMap<&str, Vec<&BotText>> = HashMap::new();
    for ((key, _), row) in &texts {
        if !is_private_text(key) {
            stored_by_key.entry(key.as_str()).or_default().push(row);
        }
    }
    let mut extra: Vec<&str> = stored_by_key
        .keys()
        .copied()
        .filter(|key| catalog_entry(key).is_none())
        .collect();
    extra.sort_unstable();
    let ordered = catalog_keys().iter().map(String::as_str).chain(extra);

    let mut text_entries = Vec::new();
    for key in ordered {
        let meta = catalog_entry(key);
        let mut rows = stored_by_key.get(key).cloned().unwrap_or_default();
        rows.sort_by(|a, b| a.lang.cmp(&b.lang));
        let hints: BTreeSet<String> = rows
            .iter()
            .flat_map(|row| sensitive_hints(Some(&row.value)))
            .collect();
        text_entries.push(TextInfo {
            key: key.to_string(),
            title: meta.map_or(key, |m| m.title.as_str()).to_string(),
            section: meta
                .map_or(OTHER_TEXT_SECTION, |m| m.section.as_str())
                .to_string(),
            langs: rows.iter().map(|row| row.lang.clone()).collect(),
            has_default: default_text(i18n, key, None).is_some(),
            hints: hints.into_iter().collect(),
        });
    }

    let mut keys: Vec<String> = known_button_keys(i18n)
        .into_iter()
        .chain(buttons.keys().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    keys.sort();
    let button_entries = keys
        .into_iter()
        .map(|key| {
            let row = buttons.get(&key);
            ButtonInfo {
                title: button_title(&key).unwrap_or(&key).to_string(),
                section: button_section(&key).to_string(),
                customized: button_customized(i18n, row),
                has_icon: row.is_some_and(|row| row.button_icon.is_some_and(|icon| icon != 0)),
                hints: row
                    .map(|row| sensitive_hints(Some(&row.button_text)))
                    .unwrap_or_default(),
                key,
            }
        })
        .collect();

    let mut sections: Vec<SectionInfo> = text_sections()
        .iter()
        .map(|section| SectionInfo {
            key: section.key.clone(),
            name: section.name.clone().unwrap_or_else(|| section.key.clone()),
            icon: section.icon.clone().unwrap_or_default(),
        })
        .collect();
    if !sections.iter().any(|s| s.key == OTHER_TEXT_SECTION) {
        sections.push(SectionInfo {
            key: OTHER_TEXT_SECTION.into(),
            name: String::new(),
            icon: String::new(),
        });
    }
    let (_, _, layout_customized) = current_layout(&buttons);
    Ok(Inventory {
        texts: text_entries,
        buttons: button_entries,
        text_sections: sections,
        button_sections: SECTION_PREFIXES
            .iter()
            .map(|(_, slug)| slug.to_string())
            .chain([OTHER_SECTION.to_string()])
            .collect(),
        layout_customized,
        last_import: last_import(ctx).await?,
    })
}

#[derive(Debug, Clone, Default)]
pub struct PackSelection<'a> {
    pub name: &'a str,
    pub text_keys: &'a [String],
    pub button_keys: &'a [String],
    pub include_layout: bool,
    pub include_icons: bool,
    pub include_defaults: bool,
}

pub async fn build_pack(ctx: &Ctx, selection: PackSelection<'_>) -> anyhow::Result<Value> {
    let i18n = &ctx.app.i18n;
    let wanted: BTreeSet<String> = selection
        .text_keys
        .iter()
        .filter(|key| !is_private_text(key))
        .cloned()
        .collect();
    let known = known_button_keys(i18n);
    let chosen: BTreeSet<&String> = selection
        .button_keys
        .iter()
        .filter(|key| known.contains(*key))
        .collect();
    let (texts_state, buttons_state) = load_state(ctx, Some(&wanted)).await?;

    let mut texts = Map::new();
    for key in &wanted {
        let mut rows: Vec<&BotText> = texts_state.values().filter(|row| row.key == *key).collect();
        rows.sort_by(|a, b| a.lang.cmp(&b.lang));
        let mut entries = Map::new();
        for row in rows {
            entries.insert(row.lang.clone(), json!({ "value": row.value }));
        }
        if entries.is_empty()
            && selection.include_defaults
            && let Some(default) = default_text(i18n, key, None)
        {
            entries.insert(DEFAULT_LANGUAGE.into(), json!({ "value": default }));
        }
        if !entries.is_empty() {
            texts.insert(key.clone(), Value::Object(entries));
        }
    }

    let mut buttons = Map::new();
    for key in chosen {
        let row = buttons_state.get(key);
        let mut entry = Map::new();
        if let Some(row) = row.filter(|row| button_customized(i18n, Some(row))) {
            if !row.button_text.is_empty() {
                entry.insert("text".into(), json!(row.button_text));
            }
            if let Some(text_en) = row.button_text_en.as_deref().filter(|text| !text.is_empty()) {
                entry.insert("text_en".into(), json!(text_en));
            }
            if let Some(style) = &row.button_style {
                let style = if style.is_empty() { "none" } else { style };
                entry.insert("style".into(), json!(style));
            }
            if selection.include_icons
                && let Some(icon) = row.button_icon.filter(|icon| *icon != 0)
            {
                entry.insert("icon".into(), json!(icon.to_string()));
            }
        } else if selection.include_defaults
            && let Some(default) = button_defaults(i18n).get(key)
        {
            entry.insert("text".into(), json!(default));
        }
        if !entry.is_empty() {
            buttons.insert(key.clone(), Value::Object(entry));
        }
    }

    let mut pack = Map::new();
    pack.insert("format".into(), json!(PACK_FORMAT));
    pack.insert("version".into(), json!(PACK_VERSION));
    pack.insert(
        "name".into(),
        json!(py_slice(py_strip(selection.name), MAX_NAME_LENGTH)),
    );
    pack.insert(
        "source".into(),
        json!({ "bot": SOURCE_BOT, "app_version": APP_VERSION, "created_at": now_ts() }),
    );
    pack.insert("texts".into(), Value::Object(texts));
    pack.insert("buttons".into(), Value::Object(buttons));
    if selection.include_layout {
        let (rows, hidden, _) = current_layout(&buttons_state);
        pack.insert("layout".into(), json!({ "rows": rows, "hidden": hidden }));
    }
    Ok(Value::Object(pack))
}

pub fn pack_counts(pack: &Value) -> Map<String, Value> {
    let texts: usize = match pack.get("texts").filter(|v| json_truthy(v)) {
        Some(Value::Object(texts)) => texts.values().map(py_len).sum(),
        _ => 0,
    };
    let buttons = pack.get("buttons").filter(|v| json_truthy(v)).map_or(0, py_len);
    let layout = i64::from(pack.get("layout").is_some_and(json_truthy));
    let mut counts = Map::new();
    counts.insert("texts".into(), json!(texts));
    counts.insert("buttons".into(), json!(buttons));
    counts.insert("layout".into(), json!(layout));
    counts
}

pub fn pack_file_name(name: &str) -> String {
    let slug = file_slug(name);
    let slug = if slug.is_empty() {
        "theme".to_string()
    } else {
        slug
    };
    let date = pgb_core::time::local_now().format("%Y%m%d");
    format!("{slug}-{date}{PACK_FILE_SUFFIX}")
}

pub fn pack_to_json(pack: &Value) -> String {
    dumps_pretty(pack)
}

fn button_snapshot(row: Option<&KeyboardButton>) -> Value {
    match row {
        None => Value::Null,
        Some(row) => json!({
            "button_text": row.button_text,
            "button_text_en": row.button_text_en,
            "button_style": row.button_style,
            "button_icon": row.button_icon,
        }),
    }
}

fn button_matches(row: Option<&KeyboardButton>, data: &ItemData) -> bool {
    let (
        Some(row),
        ItemData::Button {
            text,
            text_en,
            style,
            icon,
        },
    ) = (row, data)
    else {
        return false;
    };
    if text.as_ref().is_some_and(|text| row.button_text != *text) {
        return false;
    }
    if text_en.is_some() && row.button_text_en != *text_en {
        return false;
    }
    if let Some(style) = style {
        let wanted = if style == "none" { "" } else { style.as_str() };
        if row.button_style.as_deref() != Some(wanted) {
            return false;
        }
    }
    !icon.is_some_and(|icon| row.button_icon != Some(icon))
}

pub async fn preview(ctx: &Ctx, raw: &Value) -> Result<ParsedPack, ThemePackError> {
    let i18n = &ctx.app.i18n;
    let mut parsed = parse_pack(i18n, raw)?;
    let keys: BTreeSet<String> = parsed
        .items
        .iter()
        .filter(|item| item.kind == KIND_TEXT)
        .map(|item| item.key.clone())
        .collect();
    let (texts, buttons) = load_state(ctx, Some(&keys)).await?;
    for item in &mut parsed.items {
        if item.kind == KIND_TEXT {
            let Some(lang) = item.lang.clone() else {
                continue;
            };
            let row = texts.get(&(item.key.clone(), lang.clone()));
            item.current = match row {
                Some(row) => Some(row.value.clone()),
                None => default_text(i18n, &item.key, Some(&lang)).map(str::to_string),
            };
            if item.unusable() {
                continue;
            }
            item.status = match (row, &item.data) {
                (None, _) => STATUS_NEW,
                (Some(row), ItemData::Text(value)) if row.value == *value => STATUS_SAME,
                _ => STATUS_CHANGED,
            }
            .to_string();
        } else if item.kind == KIND_BUTTON {
            let row = buttons.get(&item.key);
            item.current = labels_summary(
                row.map(|row| row.button_text.as_str())
                    .filter(|text| !text.is_empty())
                    .or_else(|| button_defaults(i18n).get(&item.key).map(String::as_str)),
                row.and_then(|row| row.button_text_en.as_deref()),
            );
            if item.unusable() {
                continue;
            }
            item.status = if button_matches(row, &item.data) {
                STATUS_SAME
            } else if button_customized(i18n, row) {
                STATUS_CHANGED
            } else {
                STATUS_NEW
            }
            .to_string();
        } else if item.kind == KIND_LAYOUT {
            let (rows, hidden, customized) = current_layout(&buttons);
            item.current = Some(layout_summary(&rows, &hidden));
            if item.status == STATUS_INVALID {
                continue;
            }
            let same =
                matches!(&item.data, ItemData::Layout { rows: r, hidden: h } if *r == rows && *h == hidden);
            item.status = if same {
                STATUS_SAME
            } else if customized {
                STATUS_CHANGED
            } else {
                STATUS_NEW
            }
            .to_string();
        }
    }
    Ok(parsed)
}

#[derive(Debug, Clone, Default)]
pub struct ApplyResult {
    pub applied: usize,
    pub texts: usize,
    pub buttons: usize,
    pub layout: bool,
    pub reset: usize,
    pub import_id: Option<i64>,
}

fn text_snapshot(row: Option<&BotText>) -> Value {
    match row {
        None => Value::Null,
        Some(row) => json!({
            "value": row.value,
            "banner_url": row.banner_url,
            "banner_position": row.banner_position,
        }),
    }
}

struct WorkingButton {
    row: KeyboardButton,
    created: bool,
    dirty: bool,
}

async fn save_buttons(ctx: &Ctx, conn: &mut AnyConnection, buttons: &[WorkingButton]) -> DbResult<()> {
    let db = &ctx.app.db;
    for button in buttons {
        let row = &button.row;
        let fields = vec![
            ("button_text", SqlValue::from(row.button_text.as_str())),
            ("button_text_en", row.button_text_en.clone().into()),
            ("button_style", row.button_style.clone().into()),
            ("button_icon", row.button_icon.into()),
            ("sort_row", row.sort_row.into()),
            ("sort_order", row.sort_order.into()),
            ("hidden", row.hidden.into()),
        ];
        if button.created {
            let mut fields = fields;
            fields.insert(0, ("button_key", row.button_key.as_str().into()));
            db::insert::<KeyboardButton>(db, conn, fields).await?;
        } else if button.dirty {
            db::update::<KeyboardButton>(db, conn, fields, "WHERE id = ?", vec![row.id.into()]).await?;
        }
    }
    Ok(())
}

pub async fn apply(
    ctx: &Ctx,
    raw: &Value,
    item_ids: Option<&[String]>,
    actor_id: Option<i64>,
    mode: &str,
    pack_id: Option<i64>,
) -> Result<ApplyResult, ThemePackError> {
    let i18n = &ctx.app.i18n;
    let parsed = preview(ctx, raw).await?;
    let wanted: Option<HashSet<&str>> = item_ids.map(|ids| ids.iter().map(String::as_str).collect());
    let chosen: Vec<&PackItem> = parsed
        .items
        .iter()
        .filter(|item| wanted.as_ref().is_none_or(|w| w.contains(item.id.as_str())))
        .filter(|item| item.status == STATUS_NEW || item.status == STATUS_CHANGED)
        .collect();
    let replace = mode == MODE_REPLACE;
    if chosen.is_empty() && !replace {
        return Ok(ApplyResult::default());
    }
    let text_items: Vec<&PackItem> = chosen.iter().copied().filter(|i| i.kind == KIND_TEXT).collect();
    let button_items: Vec<&PackItem> = chosen.iter().copied().filter(|i| i.kind == KIND_BUTTON).collect();
    let layout_item = chosen.iter().copied().find(|i| i.kind == KIND_LAYOUT);
    let pack_texts: HashSet<(String, String)> = parsed
        .items
        .iter()
        .filter(|item| item.kind == KIND_TEXT)
        .map(|item| (item.key.clone(), item.lang.clone().unwrap_or_default()))
        .collect();
    let pack_buttons: HashSet<&str> = parsed
        .items
        .iter()
        .filter(|item| item.kind == KIND_BUTTON)
        .map(|item| item.key.as_str())
        .collect();
    let mut backup_texts: Vec<Value> = Vec::new();
    let mut backup_buttons: Vec<Value> = Vec::new();
    let mut created_buttons: Vec<String> = Vec::new();
    let mut backup_layout = Value::Null;
    let mut reset = 0usize;

    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    let text_keys: BTreeSet<String> = text_items.iter().map(|item| item.key.clone()).collect();
    let mut text_state: Vec<BotText> = text_rows(ctx, &mut tx, (!replace).then_some(&text_keys)).await?;
    let mut buttons: Vec<WorkingButton> = db::fetch_models::<KeyboardButton>(db, &mut tx, "", vec![])
        .await?
        .into_iter()
        .map(|row| WorkingButton {
            row,
            created: false,
            dirty: false,
        })
        .collect();

    if replace {
        let mut kept = Vec::new();
        for row in std::mem::take(&mut text_state) {
            if pack_texts.contains(&(row.key.clone(), row.lang.clone())) || is_private_text(&row.key) {
                kept.push(row);
                continue;
            }
            backup_texts.push(json!({ "key": row.key, "lang": row.lang, "row": text_snapshot(Some(&row)) }));
            db::delete::<BotText>(db, &mut tx, "WHERE id = ?", vec![row.id.into()]).await?;
            reset += 1;
        }
        text_state = kept;
        for button in &mut buttons {
            if pack_buttons.contains(button.row.button_key.as_str())
                || !button_customized(i18n, Some(&button.row))
            {
                continue;
            }
            backup_buttons
                .push(json!({ "key": button.row.button_key, "row": button_snapshot(Some(&button.row)) }));
            button.row.button_text = String::new();
            button.row.button_text_en = None;
            button.row.button_style = None;
            button.row.button_icon = None;
            button.dirty = true;
            reset += 1;
        }
    }

    for item in &text_items {
        let (ItemData::Text(value), Some(lang)) = (&item.data, item.lang.as_ref()) else {
            continue;
        };
        let existing = text_state
            .iter_mut()
            .find(|row| row.key == item.key && row.lang == *lang);
        backup_texts
            .push(json!({ "key": item.key, "lang": lang, "row": text_snapshot(existing.as_deref()) }));
        match existing {
            Some(row) => {
                db::update::<BotText>(
                    db,
                    &mut tx,
                    vec![("value", value.as_str().into())],
                    "WHERE id = ?",
                    vec![row.id.into()],
                )
                .await?;
                row.value = value.clone();
            }
            None => {
                let id = db::insert::<BotText>(
                    db,
                    &mut tx,
                    vec![
                        ("key", item.key.as_str().into()),
                        ("value", value.as_str().into()),
                        ("lang", lang.as_str().into()),
                    ],
                )
                .await?;
                text_state.push(BotText {
                    id: id.unwrap_or_default(),
                    key: item.key.clone(),
                    value: value.clone(),
                    lang: lang.clone(),
                    banner_url: None,
                    banner_position: None,
                });
            }
        }
    }

    if layout_item.is_some() {
        let mut layout = Map::new();
        for button in &buttons {
            let row = &button.row;
            layout.insert(
                row.button_key.clone(),
                json!([row.sort_row, row.sort_order, row.hidden]),
            );
        }
        backup_layout = Value::Object(layout);
    }

    fn ensure_button(buttons: &mut Vec<WorkingButton>, created: &mut Vec<String>, key: &str) -> usize {
        if let Some(index) = buttons.iter().position(|b| b.row.button_key == key) {
            return index;
        }
        buttons.push(WorkingButton {
            row: KeyboardButton {
                id: 0,
                button_key: key.to_string(),
                button_text: String::new(),
                button_text_en: None,
                button_style: None,
                button_icon: None,
                description: None,
                sort_row: None,
                sort_order: None,
                hidden: false,
            },
            created: true,
            dirty: true,
        });
        created.push(key.to_string());
        buttons.len() - 1
    }

    for item in &button_items {
        if !created_buttons.contains(&item.key) {
            let row = buttons
                .iter()
                .find(|b| b.row.button_key == item.key)
                .map(|b| &b.row);
            backup_buttons.push(json!({ "key": item.key, "row": button_snapshot(row) }));
        }
        let index = ensure_button(&mut buttons, &mut created_buttons, &item.key);
        let button = &mut buttons[index];
        if let ItemData::Button {
            text,
            text_en,
            style,
            icon,
        } = &item.data
        {
            if let Some(text) = text {
                button.row.button_text = text.clone();
            }
            if text_en.is_some() {
                button.row.button_text_en = text_en.clone();
            }
            if let Some(style) = style {
                button.row.button_style = Some(if style == "none" {
                    String::new()
                } else {
                    style.clone()
                });
            }
            if let Some(icon) = icon {
                button.row.button_icon = Some(*icon);
            }
            button.dirty = true;
        }
    }

    if let Some(ItemData::Layout { rows, hidden }) = layout_item.map(|item| &item.data) {
        let mut placement: HashMap<&str, (i64, i64)> = HashMap::new();
        for (row_index, keys) in rows.iter().enumerate() {
            for (position, key) in keys.iter().enumerate() {
                placement.insert(key.as_str(), (row_index as i64, position as i64));
            }
        }
        for keys in rows {
            for key in keys {
                ensure_button(&mut buttons, &mut created_buttons, key);
            }
        }
        for button in &mut buttons {
            let spot = placement.get(button.row.button_key.as_str()).copied();
            button.row.sort_row = spot.map(|s| s.0);
            button.row.sort_order = spot.map(|s| s.1);
            if spot.is_some() {
                button.row.hidden = hidden.contains(&button.row.button_key);
            }
            button.dirty = true;
        }
    }
    save_buttons(ctx, &mut tx, &buttons).await?;

    let summary = json!({
        "texts": text_items.len(),
        "buttons": button_items.len(),
        "layout": layout_item.is_some(),
        "reset": reset,
    });
    let backup = json!({
        "texts": backup_texts,
        "buttons": backup_buttons,
        "created_buttons": created_buttons,
        "layout": backup_layout,
    });
    let import_id = db::insert::<ThemePackImport>(
        db,
        &mut tx,
        vec![
            ("pack_id", pack_id.into()),
            ("actor_id", actor_id.into()),
            (
                "pack_name",
                (!parsed.name.is_empty()).then(|| parsed.name.clone()).into(),
            ),
            ("mode", if replace { MODE_REPLACE } else { MODE_MERGE }.into()),
            ("summary", py_json_dumps(&summary).into()),
            ("backup", dumps_unicode(&backup).into()),
            ("created_at", now_ts().into()),
        ],
    )
    .await?;
    tx.commit().await?;

    invalidate_keyboard_button_cache().await;
    invalidate_bot_text_cache();
    prune_imports(ctx).await;
    Ok(ApplyResult {
        applied: chosen.len(),
        texts: text_items.len(),
        buttons: button_items.len(),
        layout: layout_item.is_some(),
        reset,
        import_id,
    })
}

async fn prune_imports(ctx: &Ctx) {
    let result: DbResult<()> = async {
        let db = &ctx.app.db;
        let mut tx = db.pool().begin().await?;
        let rows = db::fetch_models::<ThemePackImport>(db, &mut tx, "ORDER BY id DESC", vec![]).await?;
        for row in rows.into_iter().skip(KEEP_IMPORTS) {
            db::delete::<ThemePackImport>(db, &mut tx, "WHERE id = ?", vec![row.id.into()]).await?;
        }
        tx.commit().await
    }
    .await;
    if let Err(err) = result {
        tracing::warn!("theme pack: could not prune old imports: {err}");
    }
}

async fn newest_import(ctx: &Ctx, conn: &mut AnyConnection) -> DbResult<Option<ThemePackImport>> {
    let db = &ctx.app.db;
    db::fetch_model::<ThemePackImport>(db, conn, "ORDER BY id DESC LIMIT 1", vec![]).await
}

pub async fn last_import(ctx: &Ctx) -> anyhow::Result<Option<ImportInfo>> {
    let mut conn = ctx.app.db.pool().acquire().await?;
    let Some(row) = newest_import(ctx, &mut conn).await? else {
        return Ok(None);
    };
    let summary = match serde_json::from_str::<Value>(row.summary.as_deref().unwrap_or("{}")) {
        Ok(Value::Object(map)) => map,
        Ok(other) => anyhow::bail!("theme pack import summary is not an object: {other}"),
        Err(_) => Map::new(),
    };
    Ok(Some(ImportInfo {
        id: row.id,
        pack_name: row.pack_name.unwrap_or_default(),
        pack_id: row.pack_id,
        mode: row.mode,
        created_at: row.created_at,
        restored: row.restored_at.is_some(),
        summary,
    }))
}

fn str_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

pub async fn undo_last_import(ctx: &Ctx) -> Result<Option<i64>, ThemePackError> {
    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    let Some(record) = newest_import(ctx, &mut tx).await? else {
        return Ok(None);
    };
    if record.restored_at.is_some() {
        return Ok(None);
    }
    let backup: Value = serde_json::from_str(&record.backup)?;
    let key_column = quote(db.dialect(), "key");

    for entry in backup
        .get("texts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let key = str_field(entry, "key").unwrap_or_default();
        let lang = str_field(entry, "lang").unwrap_or_default();
        let row = db::fetch_model::<BotText>(
            db,
            &mut tx,
            &format!("WHERE {key_column} = ? AND lang = ?"),
            vec![key.as_str().into(), lang.as_str().into()],
        )
        .await?;
        let old = entry.get("row").filter(|old| !old.is_null());
        let Some(old) = old else {
            if let Some(row) = row {
                db::delete::<BotText>(db, &mut tx, "WHERE id = ?", vec![row.id.into()]).await?;
            }
            continue;
        };
        let value = str_field(old, "value").unwrap_or_default();
        let banner_url = str_field(old, "banner_url");
        let banner_position = str_field(old, "banner_position");
        match row {
            None => {
                db::insert::<BotText>(
                    db,
                    &mut tx,
                    vec![
                        ("key", key.into()),
                        ("value", value.into()),
                        ("lang", lang.into()),
                        ("banner_url", banner_url.into()),
                        ("banner_position", banner_position.into()),
                    ],
                )
                .await?;
            }
            Some(row) => {
                db::update::<BotText>(
                    db,
                    &mut tx,
                    vec![
                        ("value", value.into()),
                        ("banner_url", banner_url.into()),
                        ("banner_position", banner_position.into()),
                    ],
                    "WHERE id = ?",
                    vec![row.id.into()],
                )
                .await?;
            }
        }
    }

    let mut buttons: BTreeMap<String, WorkingButton> =
        db::fetch_models::<KeyboardButton>(db, &mut tx, "", vec![])
            .await?
            .into_iter()
            .map(|row| {
                (
                    row.button_key.clone(),
                    WorkingButton {
                        row,
                        created: false,
                        dirty: false,
                    },
                )
            })
            .collect();
    for entry in backup
        .get("buttons")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let key = str_field(entry, "key").unwrap_or_default();
        let (Some(button), Some(old)) = (
            buttons.get_mut(&key),
            entry.get("row").filter(|old| !old.is_null()),
        ) else {
            continue;
        };
        button.row.button_text = str_field(old, "button_text").unwrap_or_default();
        button.row.button_text_en = str_field(old, "button_text_en");
        button.row.button_style = str_field(old, "button_style");
        button.row.button_icon = old.get("button_icon").and_then(Value::as_i64);
        button.dirty = true;
    }
    if let Some(Value::Object(layout)) = backup.get("layout") {
        for (key, button) in &mut buttons {
            if let Some(spot) = layout.get(key) {
                button.row.sort_row = spot.get(0).and_then(Value::as_i64);
                button.row.sort_order = spot.get(1).and_then(Value::as_i64);
                button.row.hidden = spot.get(2).is_some_and(json_truthy);
                button.dirty = true;
            }
        }
    }
    let created: HashSet<String> = backup
        .get("created_buttons")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let mut remaining = Vec::new();
    for (key, button) in buttons {
        if created.contains(&key) {
            db::delete::<KeyboardButton>(db, &mut tx, "WHERE id = ?", vec![button.row.id.into()]).await?;
        } else {
            remaining.push(button);
        }
    }
    save_buttons(ctx, &mut tx, &remaining).await?;
    db::update::<ThemePackImport>(
        db,
        &mut tx,
        vec![("restored_at", now_ts().into())],
        "WHERE id = ?",
        vec![record.id.into()],
    )
    .await?;
    tx.commit().await?;

    invalidate_keyboard_button_cache().await;
    invalidate_bot_text_cache();
    Ok(Some(record.id))
}

pub fn pack_from_items(parsed: &ParsedPack, name: Option<&str>) -> Value {
    let mut texts = Map::new();
    let mut buttons = Map::new();
    let mut layout = None;
    for item in &parsed.items {
        if item.unusable() || item.data.is_empty() {
            continue;
        }
        match (&item.data, item.lang.as_ref()) {
            (ItemData::Text(value), Some(lang)) if item.kind == KIND_TEXT => {
                let langs = texts
                    .entry(item.key.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Value::Object(langs) = langs {
                    langs.insert(lang.clone(), json!({ "value": value }));
                }
            }
            (
                ItemData::Button {
                    text,
                    text_en,
                    style,
                    icon,
                },
                _,
            ) => {
                let mut entry = Map::new();
                if let Some(text) = text {
                    entry.insert("text".into(), json!(text));
                }
                if let Some(text_en) = text_en {
                    entry.insert("text_en".into(), json!(text_en));
                }
                if let Some(style) = style {
                    entry.insert("style".into(), json!(style));
                }
                if let Some(icon) = icon {
                    entry.insert("icon".into(), json!(icon.to_string()));
                }
                buttons.insert(item.key.clone(), Value::Object(entry));
            }
            (ItemData::Layout { rows, hidden }, _) => {
                layout = Some(json!({ "rows": rows, "hidden": hidden }));
            }
            _ => {}
        }
    }
    let source_text = |key: &str| {
        parsed
            .source
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let created_at = parsed
        .source
        .get("created_at")
        .filter(|v| json_truthy(v))
        .cloned()
        .unwrap_or_else(|| json!(now_ts()));
    let name = name.unwrap_or(&parsed.name);
    let mut pack = Map::new();
    pack.insert("format".into(), json!(PACK_FORMAT));
    pack.insert("version".into(), json!(PACK_VERSION));
    pack.insert("name".into(), json!(py_slice(py_strip(name), MAX_NAME_LENGTH)));
    pack.insert(
        "source".into(),
        json!({
            "bot": source_text("bot").unwrap_or_else(|| SOURCE_BOT.to_string()),
            "app_version": source_text("app_version").unwrap_or_else(|| APP_VERSION.to_string()),
            "created_at": created_at,
        }),
    );
    pack.insert("texts".into(), Value::Object(texts));
    pack.insert("buttons".into(), Value::Object(buttons));
    if let Some(layout) = layout {
        pack.insert("layout".into(), layout);
    }
    Value::Object(pack)
}

fn load_data(row: &ThemePack) -> Value {
    match serde_json::from_str::<Value>(&row.data) {
        Ok(value @ Value::Object(_)) => value,
        _ => Value::Object(Map::new()),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryEntry {
    pub id: i64,
    pub name: String,
    pub source_bot: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub counts: Map<String, Value>,
    pub active: bool,
}

fn library_entry(row: &ThemePack, active_id: Option<i64>) -> LibraryEntry {
    LibraryEntry {
        id: row.id,
        name: row.name.clone(),
        source_bot: row.source_bot.clone().unwrap_or_default(),
        created_at: row.created_at,
        updated_at: row.updated_at,
        counts: pack_counts(&load_data(row)),
        active: Some(row.id) == active_id,
    }
}

pub async fn active_pack_id(ctx: &Ctx) -> DbResult<Option<i64>> {
    let mut conn = ctx.app.db.pool().acquire().await?;
    Ok(newest_import(ctx, &mut conn)
        .await?
        .filter(|row| row.restored_at.is_none())
        .and_then(|row| row.pack_id))
}

pub async fn list_packs(ctx: &Ctx) -> DbResult<Vec<LibraryEntry>> {
    let active_id = active_pack_id(ctx).await?;
    let db = &ctx.app.db;
    let mut conn = db.pool().acquire().await?;
    let rows = db::fetch_models::<ThemePack>(db, &mut conn, "ORDER BY updated_at DESC", vec![]).await?;
    Ok(rows.iter().map(|row| library_entry(row, active_id)).collect())
}

pub async fn get_pack(ctx: &Ctx, pack_id: i64) -> DbResult<Option<(LibraryEntry, Value)>> {
    let db = &ctx.app.db;
    let row = {
        let mut conn = db.pool().acquire().await?;
        db::fetch_model::<ThemePack>(db, &mut conn, "WHERE id = ?", vec![pack_id.into()]).await?
    };
    let Some(row) = row else {
        return Ok(None);
    };
    let active_id = active_pack_id(ctx).await?;
    Ok(Some((library_entry(&row, active_id), load_data(&row))))
}

#[derive(Debug, Clone)]
pub struct SaveResult {
    pub pack_id: Option<i64>,
    pub dropped: Vec<PackItem>,
    pub error: Option<&'static str>,
}

pub async fn save_pack(
    ctx: &Ctx,
    raw: &Value,
    pack_id: Option<i64>,
    name: &str,
    actor_id: Option<i64>,
    strict: bool,
) -> Result<SaveResult, ThemePackError> {
    let parsed = parse_pack(&ctx.app.i18n, raw)?;
    let dropped: Vec<PackItem> = parsed.items.iter().filter(|i| i.unusable()).cloned().collect();
    if strict && !dropped.is_empty() {
        return Ok(SaveResult {
            pack_id: None,
            dropped,
            error: Some("invalid_entries"),
        });
    }
    let base = [name, parsed.name.as_str()]
        .into_iter()
        .find(|n| !n.is_empty())
        .unwrap_or(DEFAULT_PACK_NAME);
    let clean_name = py_slice(py_strip(base), MAX_NAME_LENGTH).to_string();
    let pack = pack_from_items(&parsed, Some(&clean_name));
    let has_content = ["texts", "buttons", "layout"]
        .iter()
        .any(|key| pack.get(*key).is_some_and(json_truthy));
    if !has_content {
        return Err(PackError("empty").into());
    }
    let now = now_ts();
    let source_bot: String = pack["source"]["bot"]
        .as_str()
        .map(|bot| py_slice(bot, 40).to_string())
        .unwrap_or_default();
    let data = pack_to_json(&pack);
    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    let saved_id = match pack_id {
        None => {
            let count = db::fetch_models::<ThemePack>(db, &mut tx, "", vec![])
                .await?
                .len();
            if count >= MAX_LIBRARY_PACKS {
                return Ok(SaveResult {
                    pack_id: None,
                    dropped,
                    error: Some("library_full"),
                });
            }
            db::insert::<ThemePack>(
                db,
                &mut tx,
                vec![
                    ("name", clean_name.into()),
                    ("data", data.into()),
                    ("source_bot", source_bot.into()),
                    ("created_by", actor_id.into()),
                    ("created_at", now.into()),
                    ("updated_at", now.into()),
                ],
            )
            .await?
        }
        Some(pack_id) => {
            if db::fetch_model::<ThemePack>(db, &mut tx, "WHERE id = ?", vec![pack_id.into()])
                .await?
                .is_none()
            {
                return Ok(SaveResult {
                    pack_id: None,
                    dropped,
                    error: Some("not_found"),
                });
            }
            db::update::<ThemePack>(
                db,
                &mut tx,
                vec![
                    ("name", clean_name.into()),
                    ("data", data.into()),
                    ("source_bot", source_bot.into()),
                    ("updated_at", now.into()),
                ],
                "WHERE id = ?",
                vec![pack_id.into()],
            )
            .await?;
            Some(pack_id)
        }
    };
    tx.commit().await?;
    Ok(SaveResult {
        pack_id: saved_id,
        dropped,
        error: None,
    })
}

pub async fn delete_pack(ctx: &Ctx, pack_id: i64) -> DbResult<bool> {
    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    let deleted = db::delete::<ThemePack>(db, &mut tx, "WHERE id = ?", vec![pack_id.into()]).await?;
    tx.commit().await?;
    Ok(deleted > 0)
}

pub fn error_text(code: &str) -> &'static str {
    let key = match code {
        "not_a_pack" => "theme_packs.not_a_pack",
        "newer_version" => "theme_packs.newer_version",
        "too_large" => "theme_packs.too_large",
        "too_many_entries" => "theme_packs.too_many_entries",
        "empty" => "theme_packs.empty",
        "webapp_only" => "theme_packs.webapp_only",
        "library_full" => "theme_packs.library_full",
        "not_found" => "theme_packs.not_found",
        "invalid_entries" => "theme_packs.invalid_entries",
        "no_source" => "theme_packs.no_source",
        "bad_mode" => "theme_packs.bad_mode",
        _ => "api_common.operation_failed",
    };
    fa(key)
}

pub fn share_caption(entry: &LibraryEntry) -> String {
    let count = |key: &str| entry.counts.get(key).and_then(Value::as_i64).unwrap_or(0);
    let layout = if count("layout") != 0 {
        fa("theme_packs.share_layout")
    } else {
        ""
    };
    tr(
        "theme_packs.share_caption",
        &[
            ("name", &entry.name),
            ("texts", &count("texts")),
            ("buttons", &count("buttons")),
            ("layout", &layout),
        ],
    )
}
