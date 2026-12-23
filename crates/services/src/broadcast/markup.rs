use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use grammers_tl_types as tl;
use pgb_telegram::InlineKeyboard;
use serde_json::{Map, Value, json};

const STYLE_FIELDS: [&str; 4] = ["bg_primary", "bg_danger", "bg_success", "icon"];

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|f| f != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn serialize_style_value(style: &Value) -> Option<Value> {
    let Value::Object(map) = style else {
        return None;
    };
    let mut out = Map::new();
    for key in STYLE_FIELDS {
        if let Some(value) = map.get(key)
            && truthy(value)
        {
            out.insert(key.to_string(), value.clone());
        }
    }
    Some(Value::Object(out))
}

fn serialize_tl_style(style: &tl::enums::KeyboardButtonStyle) -> Option<Value> {
    let tl::enums::KeyboardButtonStyle::Style(style) = style;
    let mut out = Map::new();
    if style.bg_primary {
        out.insert("bg_primary".into(), Value::Bool(true));
    }
    if style.bg_danger {
        out.insert("bg_danger".into(), Value::Bool(true));
    }
    if style.bg_success {
        out.insert("bg_success".into(), Value::Bool(true));
    }
    if let Some(icon) = style.icon.filter(|icon| *icon != 0) {
        out.insert("icon".into(), json!(icon));
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

fn serialize_style(style: &Value) -> Option<Value> {
    match style {
        Value::Null => None,
        Value::Object(_) => serialize_style_value(style),
        _ => None,
    }
}

fn serialize_button_item(button: &tl::enums::KeyboardInlineButton) -> Option<Value> {
    let tl::enums::KeyboardInlineButton::Button(button) = button;
    let mut item = Map::new();
    item.insert("text".into(), Value::String(button.text.clone()));
    if let Some(style) = button.style.as_ref().and_then(serialize_tl_style) {
        item.insert("style".into(), style);
    }
    use tl::enums::InlineButtonType as T;
    match &button.r#type {
        T::Url(url) => {
            item.insert("type".into(), "url".into());
            item.insert("url".into(), Value::String(url.url.clone()));
        }
        T::Callback(callback) => {
            item.insert("type".into(), "callback".into());
            item.insert("data".into(), Value::String(STANDARD.encode(&callback.data)));
        }
        T::SwitchInline(switch) => {
            item.insert("type".into(), "switch_inline".into());
            item.insert("query".into(), Value::String(switch.query.clone()));
            item.insert("same_peer".into(), Value::Bool(switch.same_peer));
        }
        T::WebView(view) => {
            item.insert("type".into(), "web_view".into());
            item.insert("url".into(), Value::String(view.url.clone()));
        }
        T::Copy(copy) => {
            item.insert("type".into(), "copy".into());
            item.insert("copy_text".into(), Value::String(copy.copy_text.clone()));
        }
        _ => return None,
    }
    Some(Value::Object(item))
}

pub fn serialize_reply_markup(markup: Option<&tl::enums::ReplyMarkup>) -> Option<Vec<Value>> {
    let Some(tl::enums::ReplyMarkup::ReplyInlineMarkup(markup)) = markup else {
        return None;
    };
    let rows: Vec<Value> = markup
        .rows
        .iter()
        .filter_map(|row| {
            let tl::enums::KeyboardInlineButtonRow::Row(row) = row;
            let items: Vec<Value> = row.buttons.iter().filter_map(serialize_button_item).collect();
            (!items.is_empty()).then_some(Value::Array(items))
        })
        .collect();
    (!rows.is_empty()).then_some(rows)
}

pub fn sanitize_button_rows(rows: &Value) -> Option<Vec<Value>> {
    let Value::Array(rows) = rows else {
        return None;
    };
    let fixed: Vec<Value> = rows
        .iter()
        .filter_map(|row| {
            let Value::Array(items) = row else {
                return None;
            };
            let clean: Vec<Value> = items
                .iter()
                .filter_map(|item| {
                    let Value::Object(map) = item else {
                        return None;
                    };
                    let mut clean = map.clone();
                    if let Some(style) = clean.get("style").cloned() {
                        clean.insert("style".into(), serialize_style(&style).unwrap_or(Value::Null));
                    }
                    Some(Value::Object(clean))
                })
                .collect();
            (!clean.is_empty()).then_some(Value::Array(clean))
        })
        .collect();
    (!fixed.is_empty()).then_some(fixed)
}

pub fn deserialize_buttons(data: Option<&Value>) -> Option<InlineKeyboard> {
    let data = data.filter(|value| truthy(value))?;
    let rows = sanitize_button_rows(data)?;
    match pgb_telegram::buttons::from_json(&Value::Array(rows)) {
        Ok(keyboard) => keyboard,
        Err(err) => {
            tracing::warn!("broadcast buttons could not be rebuilt: {err}");
            None
        }
    }
}

pub fn sanitize_payload_json(payload: &Value) -> Value {
    let mut clean = payload.as_object().cloned().unwrap_or_default();
    if let Some(buttons) = clean.get("buttons").filter(|value| !value.is_null()).cloned() {
        clean.insert(
            "buttons".into(),
            sanitize_button_rows(&buttons).map_or(Value::Null, Value::Array),
        );
    }
    Value::Object(clean)
}
