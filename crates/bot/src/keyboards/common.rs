use pgb_core::i18n::{I18n, tr};
use std::sync::OnceLock;

use grammers_tl_types as tl;
use pgb_core::Db;
use pgb_core::send_queue::ButtonStyle;
use pgb_domain::models::{HelpButton, KeyboardButton};
use pgb_domain::repo::keyboards;
use pgb_services::theme::catalog::glass_text;
use pgb_telegram::format::pystr::py_int_str;
use regex::Regex;

use super::markup::{InlineButton, InlineKind, ReplyButton, ReplyKind};
use super::registry::{button_default_or_key, style_label};

pub fn create_button(text: impl Into<String>) -> ReplyButton {
    ReplyButton::text(text)
}

pub fn glass_inline_button(label: &str, data: impl Into<Vec<u8>>) -> InlineButton {
    InlineButton::inline(glass_text(label), data)
}

pub fn glass_url_button(label: &str, url: impl Into<String>) -> InlineButton {
    InlineButton::url(glass_text(label), url)
}

pub const KEYBOARD_CONFIG_STEPS: [&str; 1] = ["keyboard_btn_set_icon"];

pub fn is_keyboard_config_step(step: Option<&str>) -> bool {
    match step {
        Some(step) if !step.is_empty() => {
            step.starts_with("edit_keyboard:") || KEYBOARD_CONFIG_STEPS.contains(&step)
        }
        _ => false,
    }
}

pub fn is_wizard_step(step: Option<&str>) -> bool {
    let Some(step) = step.filter(|step| !step.is_empty()) else {
        return false;
    };
    if is_keyboard_config_step(Some(step)) {
        return true;
    }
    matches!(step, "sendSupport" | "support")
}

fn emoji_link_patterns() -> &'static [Regex; 2] {
    static PATTERNS: OnceLock<[Regex; 2]> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            Regex::new(r"emoji/(\d+)").expect("valid regex"),
            Regex::new(r"tg://emoji\?id=(\d+)").expect("valid regex"),
        ]
    })
}

pub fn extract_custom_emoji_document_id(
    text: &str,
    entities: &[tl::enums::MessageEntity],
    media: Option<&tl::enums::MessageMedia>,
) -> Option<i64> {
    for entity in entities {
        if let tl::enums::MessageEntity::CustomEmoji(emoji) = entity {
            return Some(emoji.document_id);
        }
    }

    let text = pgb_domain::pyfmt::py_strip(text);
    for pattern in emoji_link_patterns() {
        if let Some(found) = pattern.captures(text).and_then(|caps| caps.get(1))
            && let Ok(id) = found.as_str().parse::<i64>()
        {
            return Some(id);
        }
    }

    if !text.is_empty()
        && text.chars().all(char::is_numeric)
        && let Some(id) = py_int_str(text)
    {
        return Some(id);
    }

    let Some(tl::enums::MessageMedia::Document(media)) = media else {
        return None;
    };
    let Some(tl::enums::Document::Document(document)) = &media.document else {
        return None;
    };
    if document.id == 0 {
        return None;
    }
    let is_custom_emoji = document
        .attributes
        .iter()
        .any(|attr| matches!(attr, tl::enums::DocumentAttribute::CustomEmoji(_)));
    if is_custom_emoji || document.mime_type == "application/x-tgsticker" {
        return Some(document.id);
    }
    None
}

pub fn build_telegram_button_style(style: Option<&str>, icon: Option<i64>) -> Option<ButtonStyle> {
    let style = style.filter(|style| !style.is_empty());
    let mut built = ButtonStyle::default();
    match style {
        None => {}
        Some("primary") => built.bg_primary = true,
        Some("danger") => built.bg_danger = true,
        Some("success") => built.bg_success = true,
        Some(_) => return None,
    }
    built.icon = icon;
    (style.is_some() || icon.is_some()).then_some(built)
}

pub fn stored_button_style(button: Option<&KeyboardButton>) -> Option<ButtonStyle> {
    let button = button?;
    let style = button.button_style.as_deref().filter(|style| !style.is_empty());
    let icon = button.button_icon;
    if style.is_none() && icon.is_none_or(|icon| icon == 0) {
        return None;
    }
    build_telegram_button_style(style, icon)
}

pub fn style_display_label(style: Option<&str>) -> String {
    if style == Some("") {
        return tr("common.no_color", &[]);
    }
    style_label(style).map_or_else(|| tr("common.default_color", &[]), str::to_string)
}

pub fn icon_display_label(icon: Option<i64>) -> String {
    match icon {
        Some(icon) if icon != 0 => icon.to_string(),
        _ => tr("common.none", &[]),
    }
}

pub fn styled_callback_button(
    text: impl Into<String>,
    data: impl Into<Vec<u8>>,
    style: Option<ButtonStyle>,
) -> InlineButton {
    InlineButton {
        text: text.into(),
        kind: InlineKind::Callback(data.into()),
        style,
    }
}

pub fn styled_copy_button(
    text: impl Into<String>,
    copy_text: impl Into<String>,
    style: Option<ButtonStyle>,
) -> InlineButton {
    InlineButton {
        text: text.into(),
        kind: InlineKind::Copy(copy_text.into()),
        style,
    }
}

pub fn styled_webview_button(
    text: impl Into<String>,
    url: impl Into<String>,
    style: Option<ButtonStyle>,
) -> InlineButton {
    InlineButton {
        text: text.into(),
        kind: InlineKind::WebView(url.into()),
        style,
    }
}

pub fn styled_url_button(
    text: impl Into<String>,
    url: impl Into<String>,
    style: Option<ButtonStyle>,
) -> InlineButton {
    InlineButton {
        text: text.into(),
        kind: InlineKind::Url(url.into()),
        style,
    }
}

pub fn styled_simple_webview_button(
    text: impl Into<String>,
    url: impl Into<String>,
    style: Option<ButtonStyle>,
) -> ReplyButton {
    ReplyButton {
        text: text.into(),
        kind: ReplyKind::SimpleWebView(url.into()),
        style,
    }
}

pub fn styled_reply_button(text: impl Into<String>, style: Option<ButtonStyle>) -> ReplyButton {
    ReplyButton {
        text: text.into(),
        kind: ReplyKind::Text,
        style,
    }
}

pub fn help_button_style(style: Option<&str>, icon: Option<i64>) -> Option<ButtonStyle> {
    build_telegram_button_style(style, icon)
}

pub async fn keyboard_button_config(
    db: &Db,
    key: &str,
    default: &str,
    default_style: Option<&str>,
    default_icon: Option<i64>,
) -> (String, Option<ButtonStyle>) {
    let button = keyboards::get_button(db, key).await;
    let text = keyboards::get_button_text(db, key, Some(default)).await;
    let stored_style = button.as_ref().and_then(|b| b.button_style.as_deref());
    let clear_default_style = button.is_some() && stored_style == Some("");
    let style = if clear_default_style {
        None
    } else {
        match stored_style {
            Some(style) if !style.is_empty() => Some(style),
            _ => default_style,
        }
    };
    let icon = match button.as_ref().and_then(|b| b.button_icon) {
        Some(icon) => Some(icon),
        None if clear_default_style => None,
        None => default_icon,
    };
    (text, build_telegram_button_style(style, icon))
}

pub async fn keyboard_button_plain(db: &Db, key: &str) -> (String, Option<ButtonStyle>) {
    let default = button_default_or_key(I18n::global(), key);
    keyboard_button_config(db, key, default, None, None).await
}

fn help_text(button: &HelpButton) -> String {
    pgb_domain::pyfmt::py_strip(button.button_text.as_deref().unwrap_or_default()).to_string()
}

pub fn build_help_url_button(button: &HelpButton) -> Option<InlineButton> {
    let text = help_text(button);
    let url = pgb_domain::pyfmt::py_strip(button.button_url.as_deref().unwrap_or_default());
    if text.is_empty() || url.is_empty() {
        return None;
    }
    let style = help_button_style(button.button_style.as_deref(), button.button_icon);
    Some(styled_url_button(text, url, style))
}

pub fn build_help_button(button: &HelpButton) -> Option<InlineButton> {
    match button.callback_key.as_deref() {
        Some(key) if !key.is_empty() => {
            let data = format!("Download_{key}");
            let style = help_button_style(button.button_style.as_deref(), button.button_icon);
            Some(match style {
                Some(style) => styled_callback_button(help_text(button), data, Some(style)),
                None => InlineButton::inline(help_text(button), data),
            })
        }
        _ => build_help_url_button(button),
    }
}

pub fn chunk_rows<T: Clone>(items: &[T], size: usize) -> Vec<Vec<T>> {
    items.chunks(size.max(1)).map(<[T]>::to_vec).collect()
}
