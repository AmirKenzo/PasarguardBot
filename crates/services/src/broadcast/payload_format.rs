use pgb_core::i18n::fa;
use serde_json::Value;

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

pub fn format_label(mode: Option<&str>) -> &'static str {
    match mode {
        Some("rich") => "✨ Rich",
        _ => fa("broadcast.format_normal"),
    }
}

pub fn is_text_only_payload(payload: &Value) -> bool {
    if truthy(payload.get("is_forward")) || truthy(payload.get("media")) {
        return false;
    }
    if truthy(payload.get("message_ids")) && truthy(payload.get("from_chat")) {
        return false;
    }
    match payload.get("text") {
        None | Some(Value::Null) => false,
        Some(Value::String(text)) => !text.trim().is_empty(),
        Some(other) => !other.to_string().trim().is_empty() && truthy(Some(other)),
    }
}

pub fn supports_rich_format(payload: &Value) -> bool {
    is_text_only_payload(payload)
}

pub fn selectable_types(payload: &Value) -> &'static [&'static str] {
    if supports_rich_format(payload) {
        &["normal", "rich"]
    } else {
        &["normal"]
    }
}

pub fn set_message_type(payload: &Value, mode: &str) -> (Value, Option<&'static str>) {
    let mut updated = payload.as_object().cloned().unwrap_or_default();
    if mode == "rich" {
        if !supports_rich_format(payload) {
            return (Value::Object(updated), Some(fa("broadcast.rich_text_only")));
        }
        updated.insert("parse_mode".into(), Value::String("rich".into()));
    } else {
        updated.remove("parse_mode");
    }
    (Value::Object(updated), None)
}
