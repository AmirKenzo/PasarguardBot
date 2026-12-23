use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use pgb_core::Db;
use pgb_core::I18n;
use pgb_core::i18n::{DEFAULT_LANGUAGE, current_language, normalize_language};

use crate::pyfmt::py_strip;
use crate::repo::{bot_texts, keyboards};

pub const BOT_TEXTS_NAMESPACE: &str = "bot_texts";

const TEXT_CACHE_TTL: Duration = Duration::from_secs(60);
const TEXT_CACHE_PRUNE_ABOVE: usize = 512;

type TextCache = Mutex<HashMap<(String, &'static str), (Instant, Option<String>)>>;

fn text_cache() -> &'static TextCache {
    static CACHE: OnceLock<TextCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub fn invalidate_bot_text_cache() {
    if let Ok(mut cache) = text_cache().lock() {
        cache.clear();
    }
}

fn text_language(lang: Option<&str>) -> &'static str {
    match lang {
        Some(lang) => normalize_language(Some(lang)),
        None => current_language(),
    }
}

fn catalog_text(key: &str, lang: &str) -> Option<String> {
    I18n::global()
        .translation(&format!("{BOT_TEXTS_NAMESPACE}.{key}"), lang)
        .map(str::to_string)
}

/// The admin's text in `lang`, its catalog text, then the same two of the default language.
/// Without `lang` the language of the user being answered is used.
pub async fn get_bot_text(db: &Db, key: &str, default: &str, lang: Option<&str>) -> String {
    let lang = text_language(lang);
    if let Some(text) = stored_text(db, key, lang).await {
        return text;
    }
    if lang != DEFAULT_LANGUAGE {
        if let Some(text) = catalog_text(key, lang) {
            return text;
        }
        if let Some(text) = stored_text(db, key, DEFAULT_LANGUAGE).await {
            return text;
        }
    }
    default.to_string()
}

async fn stored_text(db: &Db, key: &str, lang: &'static str) -> Option<String> {
    let cache_key = (key.to_string(), lang);
    if let Ok(cache) = text_cache().lock()
        && let Some((at, value)) = cache.get(&cache_key)
        && at.elapsed() <= TEXT_CACHE_TTL
    {
        return value.clone();
    }
    let text = bot_texts::get_text(db, key, Some(lang)).await;
    if let Ok(mut cache) = text_cache().lock() {
        let now = Instant::now();
        cache.insert(cache_key, (now, text.clone()));
        if cache.len() > TEXT_CACHE_PRUNE_ABOVE {
            cache.retain(|_, (at, _)| now.duration_since(*at) <= TEXT_CACHE_TTL);
        }
    }
    text
}

pub fn default_bot_text(i18n: &I18n, key: &str, lang: Option<&str>) -> Option<String> {
    i18n.lookup(&format!("{BOT_TEXTS_NAMESPACE}.{key}"), lang)
        .map(str::to_string)
}

pub fn default_bot_texts(i18n: &I18n) -> HashMap<String, String> {
    i18n.namespace(BOT_TEXTS_NAMESPACE, Some(DEFAULT_LANGUAGE))
}

const IR_GATEWAYS_JSON: &str = include_str!("../data/ir_gateways.json");

#[derive(Debug, Clone, serde::Deserialize)]
pub struct IrGateway {
    pub key: String,
    pub emoji: String,
    pub title: String,
}

pub fn ir_gateways() -> Vec<IrGateway> {
    serde_json::from_str(IR_GATEWAYS_JSON).unwrap_or_default()
}

pub fn ir_gateway_button_key(gateway: &str) -> String {
    format!("in.balance.{gateway}")
}

pub fn keyboard_button_defaults(i18n: &I18n, lang: &str) -> HashMap<String, String> {
    let mut defaults = i18n.namespace("buttons", Some(lang));
    for gateway in ir_gateways() {
        let label = i18n.t(
            "button_templates.gateway_payment",
            Some(lang),
            &[("emoji", &gateway.emoji), ("title", &gateway.title)],
        );
        defaults.insert(ir_gateway_button_key(&gateway.key), label);
    }
    defaults
}

pub fn keyboard_button_default(i18n: &I18n, key: &str, lang: &str) -> Option<String> {
    if let Some(label) = i18n.translation(&format!("buttons.{key}"), lang) {
        return Some(label.to_string());
    }
    let gateway = ir_gateways()
        .into_iter()
        .find(|gateway| ir_gateway_button_key(&gateway.key) == key)?;
    let template = i18n.translation("button_templates.gateway_payment", lang)?;
    Some(pgb_core::i18n::fill(
        template,
        &[("emoji", &gateway.emoji), ("title", &gateway.title)],
    ))
}

pub async fn get_button_text(db: &Db, button_key: &str, default: Option<&str>) -> String {
    keyboards::get_button_text(db, button_key, default).await
}

const GLASS_LEFT: &str = "\u{300c}";
const GLASS_RIGHT: &str = "\u{300d}";

fn glass_inner(label: &str) -> Option<&str> {
    py_strip(label)
        .strip_prefix(GLASS_LEFT)
        .and_then(|rest| rest.strip_suffix(GLASS_RIGHT))
}

pub fn is_glass_text(label: &str) -> bool {
    glass_inner(label).is_some()
}

pub fn glass_text(label: &str) -> String {
    let label = py_strip(label);
    if label.is_empty() {
        return format!("{GLASS_LEFT}{GLASS_RIGHT}");
    }
    format!("{GLASS_LEFT} {label}{GLASS_RIGHT}")
}

pub fn unglass_text(label: &str) -> String {
    match glass_inner(label) {
        Some(inner) => py_strip(inner).to_string(),
        None => py_strip(label).to_string(),
    }
}
