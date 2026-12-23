use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use grammers_tl_types as tl;
use pgb_core::send_queue::Button;
use serde_json::Value;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ButtonError {
    #[error("Too many bytes for the data")]
    DataTooLong,
    #[error("invalid style icon: {0}")]
    InvalidIcon(String),
    #[error("invalid buttons payload")]
    InvalidPayload,
    #[error("You cannot mix inline with normal buttons")]
    MixedKeyboard,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InlineKeyboard(pub Vec<Vec<tl::enums::KeyboardInlineButton>>);

impl InlineKeyboard {
    pub fn to_reply_markup(&self) -> tl::enums::ReplyMarkup {
        tl::enums::ReplyMarkup::ReplyInlineMarkup(tl::types::ReplyInlineMarkup {
            force_reply: false,
            rows: self
                .0
                .iter()
                .map(|row| {
                    tl::enums::KeyboardInlineButtonRow::Row(tl::types::KeyboardInlineButtonRow {
                        buttons: row.clone(),
                    })
                })
                .collect(),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub fn from_buttons(rows: &[Vec<Button>]) -> Result<Option<InlineKeyboard>, ButtonError> {
    let value = serde_json::to_value(rows).map_err(|_| ButtonError::InvalidPayload)?;
    from_json(&value)
}

pub fn from_json(data: &Value) -> Result<Option<InlineKeyboard>, ButtonError> {
    if !truthy(data) {
        return Ok(None);
    }
    let Value::Array(rows) = data else {
        return Err(ButtonError::InvalidPayload);
    };
    let mut out = Vec::new();
    for row in rows {
        let Value::Array(items) = row else { continue };
        let mut built = Vec::new();
        for item in items {
            let Value::Object(_) = item else { continue };
            if let Some(button) = button_from_item(item)? {
                built.push(button);
            }
        }
        if !built.is_empty() {
            out.push(built);
        }
    }
    Ok((!out.is_empty()).then_some(InlineKeyboard(out)))
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn py_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        other => other.to_string(),
    }
}

fn field_or(item: &Value, first: &str, second: &str) -> String {
    match item.get(first) {
        Some(v) if truthy(v) => py_str(v),
        _ => item.get(second).map(py_str).unwrap_or_default(),
    }
}

fn decode_bytes(value: &str) -> Vec<u8> {
    if value.is_ascii() {
        let filtered: String = value
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
            .collect();
        if let Ok(bytes) = STANDARD.decode(filtered.as_bytes()) {
            return bytes;
        }
    }
    value.as_bytes().to_vec()
}

fn style_from(value: Option<&Value>) -> Result<Option<tl::enums::KeyboardButtonStyle>, ButtonError> {
    let Some(Value::Object(map)) = value else {
        return Ok(None);
    };
    let flag = |key: &str| map.get(key).is_some_and(truthy);
    let icon = match map.get("icon") {
        Some(v) if truthy(v) => Some(py_int_value(v)?),
        _ => None,
    };
    let style = tl::types::KeyboardButtonStyle {
        bg_primary: flag("bg_primary"),
        bg_danger: flag("bg_danger"),
        bg_success: flag("bg_success"),
        icon,
    };
    let any = style.bg_primary || style.bg_danger || style.bg_success || style.icon.is_some();
    Ok(any.then_some(tl::enums::KeyboardButtonStyle::Style(style)))
}

fn py_int_value(value: &Value) -> Result<i64, ButtonError> {
    match value {
        Value::Bool(b) => Ok(i64::from(*b)),
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
            .ok_or_else(|| ButtonError::InvalidIcon(n.to_string())),
        Value::String(s) => {
            crate::format::pystr::py_int_str(s).ok_or_else(|| ButtonError::InvalidIcon(s.clone()))
        }
        other => Err(ButtonError::InvalidIcon(other.to_string())),
    }
}

fn empty_style() -> Option<tl::enums::KeyboardButtonStyle> {
    Some(tl::enums::KeyboardButtonStyle::Style(
        tl::types::KeyboardButtonStyle {
            bg_primary: false,
            bg_danger: false,
            bg_success: false,
            icon: None,
        },
    ))
}

fn button(
    text: String,
    kind: tl::enums::InlineButtonType,
    style: Option<tl::enums::KeyboardButtonStyle>,
) -> tl::enums::KeyboardInlineButton {
    tl::enums::KeyboardInlineButton::Button(tl::types::KeyboardInlineButton {
        style,
        text,
        r#type: kind,
    })
}

fn button_from_item(item: &Value) -> Result<Option<tl::enums::KeyboardInlineButton>, ButtonError> {
    let text = item.get("text").map(py_str).unwrap_or_default();
    let style = style_from(item.get("style"))?;
    let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
    use tl::enums::InlineButtonType as T;
    use tl::types as t;
    Ok(Some(match kind {
        "url" => {
            let url = field_or(item, "url", "value");
            match style {
                Some(style) => button(text, T::Url(t::InlineButtonTypeUrl { url }), Some(style)),
                // Unstyled buttons carry an empty style object, and an empty url falls back to the text.
                None => {
                    let url = if url.is_empty() { text.clone() } else { url };
                    button(text, T::Url(t::InlineButtonTypeUrl { url }), empty_style())
                }
            }
        }
        "callback" => {
            let mut data = decode_bytes(&field_or(item, "data", "value"));
            match style {
                Some(style) => button(
                    text,
                    T::Callback(t::InlineButtonTypeCallback {
                        requires_password: false,
                        data,
                    }),
                    Some(style),
                ),
                None => {
                    if data.is_empty() {
                        data = text.as_bytes().to_vec();
                    }
                    if data.len() > 64 {
                        return Err(ButtonError::DataTooLong);
                    }
                    button(
                        text,
                        T::Callback(t::InlineButtonTypeCallback {
                            requires_password: false,
                            data,
                        }),
                        empty_style(),
                    )
                }
            }
        }
        "switch_inline" => {
            let raw = decode_bytes(&field_or(item, "query", "value"));
            let query = String::from_utf8(raw).map_err(|_| ButtonError::InvalidPayload)?;
            let same_peer = item.get("same_peer").is_some_and(truthy);
            button(
                text,
                T::SwitchInline(t::InlineButtonTypeSwitchInline {
                    same_peer,
                    query,
                    peer_types: None,
                }),
                style,
            )
        }
        "web_view" | "simple_web_view" => {
            let url = item.get("url").map(py_str).unwrap_or_default();
            button(text, web_view_type(url), style)
        }
        "copy" => {
            let copy_text = field_or(item, "copy_text", "value");
            button(text, T::Copy(t::InlineButtonTypeCopy { copy_text }), style)
        }
        _ => return Ok(None),
    }))
}

pub fn web_view_type(url: String) -> tl::enums::InlineButtonType {
    if url.starts_with("https://") {
        tl::enums::InlineButtonType::WebView(tl::types::InlineButtonTypeWebView { url })
    } else {
        tl::enums::InlineButtonType::Url(tl::types::InlineButtonTypeUrl { url })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_addresses_open_as_a_web_app() {
        use tl::enums::InlineButtonType as T;
        assert!(matches!(web_view_type("https://p/sub/a".into()), T::WebView(_)));
        assert!(matches!(
            web_view_type("http://1.2.3.4:2096/sub/a".into()),
            T::Url(_)
        ));
    }
}
