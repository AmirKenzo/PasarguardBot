use pgb_core::i18n::tr;
use pgb_domain::db::json_truthy;
use pgb_domain::models::HelpButton;
use pgb_domain::pyfmt::py_strip;
use regex::{NoExpand, Regex, RegexBuilder};
use serde_json::{Map, Value};

use crate::pyval::{py_int, py_str};

const VERSION_PLACEHOLDER: &str = "{{VERSION}}";
const SEGMENT_PLACEHOLDER: &str = "{{SEGMENT}}";
const VERSION_RE: &str = r"\d+(?:\.\d+)*";
const SEGMENT_RE: &str = r"[^_]+";

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct TargetError(pub String);

#[derive(Debug, Clone, PartialEq)]
pub struct DownloadTarget {
    pub id: String,
    pub button_text: String,
    pub button_style: Option<String>,
    pub button_icon: Option<i64>,
    pub patterns: Vec<String>,
}

pub fn new_target_id() -> String {
    hex::encode(rand::random::<[u8; 4]>())
}

pub fn pattern_to_regex(pattern: &str) -> Result<Regex, regex::Error> {
    let p = py_strip(pattern);
    if p.is_empty() {
        return Regex::new(r"[^\s\S]");
    }
    let versions = Regex::new(r"(?:%\.)+%")?;
    let p = versions
        .replace_all(p, NoExpand(VERSION_PLACEHOLDER))
        .replace("%.%.%", VERSION_PLACEHOLDER)
        .replace('%', SEGMENT_PLACEHOLDER);
    let mut body = String::from("^");
    let mut rest = p.as_str();
    while !rest.is_empty() {
        let next = [VERSION_PLACEHOLDER, SEGMENT_PLACEHOLDER]
            .iter()
            .filter_map(|marker| rest.find(marker).map(|index| (index, *marker)))
            .min_by_key(|(index, _)| *index);
        match next {
            Some((index, marker)) => {
                body.push_str(&regex::escape(&rest[..index]));
                body.push_str(if marker == VERSION_PLACEHOLDER {
                    VERSION_RE
                } else {
                    SEGMENT_RE
                });
                rest = &rest[index + marker.len()..];
            }
            None => {
                body.push_str(&regex::escape(rest));
                rest = "";
            }
        }
    }
    body.push_str(r"\n?\z");
    RegexBuilder::new(&body).case_insensitive(true).build()
}

pub fn matches_file_pattern(file_name: &str, pattern: &str) -> bool {
    let pat = py_strip(pattern);
    if pat.is_empty() {
        return false;
    }
    if pat.contains('%') {
        return pattern_to_regex(pat).is_ok_and(|re| re.is_match(file_name));
    }
    file_name.to_lowercase().contains(&pat.to_lowercase())
}

fn text_or_empty(value: Option<&Value>) -> Result<String, TargetError> {
    match value {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(value) if json_truthy(value) => Err(TargetError(format!(
            "'{}' object has no attribute 'strip'",
            type_name(value)
        ))),
        _ => Ok(String::new()),
    }
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) if number.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn iterate(value: &Value) -> Result<Vec<Value>, TargetError> {
    match value {
        Value::Array(items) => Ok(items.clone()),
        Value::Object(map) => Ok(map.keys().cloned().map(Value::String).collect()),
        Value::String(text) => Ok(text.chars().map(|c| Value::String(c.into())).collect()),
        other => Err(TargetError(format!(
            "'{}' object is not iterable",
            type_name(other)
        ))),
    }
}

pub fn normalize_target(raw: &Map<String, Value>, index: usize) -> Result<DownloadTarget, TargetError> {
    let id = py_strip(&text_or_empty(raw.get("id"))?).to_string();
    let id = if id.is_empty() { format!("t{index}") } else { id };

    let patterns_raw = raw
        .get("patterns")
        .filter(|value| json_truthy(value))
        .cloned()
        .unwrap_or(Value::Array(Vec::new()));
    let items: Vec<Value> = match &patterns_raw {
        Value::String(text) => py_splitlines(text)
            .into_iter()
            .map(py_strip)
            .filter(|line| !line.is_empty())
            .map(|line| Value::String(line.to_string()))
            .collect(),
        other => iterate(other)?,
    };
    let patterns: Vec<String> = items
        .iter()
        .map(|item| py_strip(&py_str(item)).to_string())
        .filter(|item| !item.is_empty())
        .collect();

    let button_text = match raw
        .get("button_text")
        .filter(|value| json_truthy(value))
        .or_else(|| raw.get("label").filter(|value| json_truthy(value)))
    {
        Some(value) => text_or_empty(Some(value))?,
        None => tr("app_files.download_button", &[("number", &(index + 1))]),
    };
    let button_text = py_strip(&button_text).to_string();

    let button_style = match raw.get("button_style") {
        None | Some(Value::Null) => None,
        Some(value) => Some(py_strip(&py_str(value)).to_string()).filter(|s| !s.is_empty()),
    };
    let button_icon = match raw.get("button_icon") {
        None | Some(Value::Null) => None,
        Some(value) => py_int(Some(value)),
    };
    Ok(DownloadTarget {
        id,
        button_text,
        button_style,
        button_icon,
        patterns,
    })
}

pub fn normalize_targets(raw: &Value) -> Result<Vec<DownloadTarget>, TargetError> {
    if !json_truthy(raw) {
        return Ok(Vec::new());
    }
    let items = match raw {
        Value::Object(map) => match map.get("targets") {
            Some(Value::Array(items)) => items,
            _ => return Ok(Vec::new()),
        },
        Value::Array(items) => items,
        _ => return Ok(Vec::new()),
    };
    items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| item.as_object().map(|map| normalize_target(map, index)))
        .collect()
}

pub fn targets_to_value(targets: &[DownloadTarget]) -> Value {
    Value::Array(
        targets
            .iter()
            .map(|target| {
                serde_json::json!({
                    "id": target.id,
                    "button_text": target.button_text,
                    "button_style": target.button_style,
                    "button_icon": target.button_icon,
                    "patterns": target.patterns,
                })
            })
            .collect(),
    )
}

pub fn categories_to_targets(categories: &Value) -> Result<Vec<DownloadTarget>, TargetError> {
    if !json_truthy(categories) {
        return Ok(Vec::new());
    }
    let Value::Object(map) = categories else {
        return Err(TargetError(format!(
            "'{}' object has no attribute 'items'",
            type_name(categories)
        )));
    };
    let mut targets = Vec::new();
    for (index, (label, keywords)) in map.iter().enumerate() {
        let keywords = match keywords {
            Value::Array(items) => items.clone(),
            other => vec![other.clone()],
        };
        let patterns: Vec<Value> = keywords
            .iter()
            .map(|k| py_strip(&py_str(k)).to_string())
            .filter(|k| !k.is_empty())
            .map(Value::String)
            .collect();
        if patterns.is_empty() {
            continue;
        }
        let mut short = py_strip(&label.replace("**", "")).to_string();
        if short.chars().count() > 28 {
            short = format!("{}…", short.chars().take(25).collect::<String>());
        }
        let mut raw = Map::new();
        raw.insert("id".into(), Value::String(format!("cat{index}")));
        raw.insert("button_text".into(), Value::String(short));
        raw.insert("patterns".into(), Value::Array(patterns));
        targets.push(normalize_target(&raw, index)?);
    }
    Ok(targets)
}

pub fn get_download_targets(app: &HelpButton) -> Result<Vec<DownloadTarget>, TargetError> {
    if let Some(raw) = &app.download_targets {
        let stored = normalize_targets(raw)?;
        if !stored.is_empty() {
            return Ok(stored);
        }
    }
    categories_to_targets(app.categories.as_ref().unwrap_or(&Value::Null))
}

pub fn find_target_for_file<'a>(
    file_name: &str,
    targets: &'a [DownloadTarget],
) -> Option<&'a DownloadTarget> {
    targets.iter().find(|target| {
        target
            .patterns
            .iter()
            .any(|pattern| matches_file_pattern(file_name, pattern))
    })
}

pub fn target_by_id<'a>(targets: &'a [DownloadTarget], target_id: &str) -> Option<&'a DownloadTarget> {
    let id = py_strip(target_id);
    targets.iter().find(|target| target.id == id)
}

fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        let is_break = matches!(
            ch,
            '\n' | '\r'
                | '\u{0b}'
                | '\u{0c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !is_break {
            continue;
        }
        lines.push(&text[start..index]);
        let mut next = index + ch.len_utf8();
        if ch == '\r' && chars.peek().is_some_and(|(_, c)| *c == '\n') {
            chars.next();
            next += 1;
        }
        start = next;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}
