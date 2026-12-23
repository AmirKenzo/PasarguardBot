use std::fmt::Write as _;

use pgb_core::encoding::b64_encode;
use pgb_core::i18n::{DEFAULT_LANGUAGE, with_language};
use pgb_core::send_queue::{Button, ButtonStyle};
use pgb_domain::language::user_language;
use pgb_domain::repo::keyboards;
use pgb_domain::texts::{default_bot_texts, get_bot_text, keyboard_button_default};

use crate::reseller::notify::send_markdown;
use crate::{Ctx, LogText};

pub const WEBAPP_PATH: &str = "/bot-reseller";
pub const OPEN_BUTTON_KEY: &str = "in.brs.open_panel";
const LOG_TYPE_RESELLER: &str = "reseller";

fn fill(text: String, values: &[(&str, String)]) -> String {
    values.iter().fold(text, |text, (key, value)| {
        text.replace(&format!("{{{key}}}"), value)
    })
}

pub async fn bot_text(ctx: &Ctx, telegram_id: i64, key: &str, values: &[(&str, String)]) -> String {
    let lang = user_language(&ctx.app, telegram_id).await;
    let default = default_bot_texts(&ctx.app.i18n)
        .remove(key)
        .unwrap_or_else(|| key.to_string());
    let text = get_bot_text(&ctx.app.db, key, &default, Some(lang)).await;
    fill(text, values)
}

fn quote_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"_.-~/".contains(&byte) {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn miniapp_ready(ctx: &Ctx) -> bool {
    ctx.app.config.webapp_url.starts_with("https://")
}

fn miniapp_deeplink(ctx: &Ctx, path: &str) -> String {
    let base = &ctx.app.config.webapp_url;
    let separator = if base.contains('?') { '&' } else { '?' };
    format!("{base}{separator}open={}", quote_path(path))
}

fn button_style(style: Option<&str>, icon: Option<i64>) -> Option<ButtonStyle> {
    let mut built = ButtonStyle::default();
    match style.filter(|s| !s.is_empty()) {
        Some("primary") => built.bg_primary = true,
        Some("danger") => built.bg_danger = true,
        Some("success") => built.bg_success = true,
        Some(_) => return None,
        None => {}
    }
    built.icon = icon;
    (built != ButtonStyle::default()).then_some(built)
}

async fn button_look(ctx: &Ctx, key: &str, default_style: Option<&str>) -> (String, Option<ButtonStyle>) {
    let default = keyboard_button_default(&ctx.app.i18n, key, DEFAULT_LANGUAGE);
    let button = keyboards::get_button(&ctx.app.db, key).await;
    let text = keyboards::get_button_text(&ctx.app.db, key, default.as_deref()).await;
    let clear_default_style = button
        .as_ref()
        .is_some_and(|b| b.button_style.as_deref() == Some(""));
    let style = if clear_default_style {
        None
    } else {
        button
            .as_ref()
            .and_then(|b| b.button_style.clone())
            .filter(|style| !style.is_empty())
            .or_else(|| default_style.map(str::to_string))
    };
    let icon = button.as_ref().and_then(|b| b.button_icon);
    (text, button_style(style.as_deref(), icon))
}

pub async fn open_panel_button(ctx: &Ctx) -> Option<Button> {
    if !miniapp_ready(ctx) {
        return None;
    }
    let (text, style) = button_look(ctx, OPEN_BUTTON_KEY, Some("primary")).await;
    Some(Button::WebView {
        text,
        url: miniapp_deeplink(ctx, WEBAPP_PATH),
        style,
    })
}

pub async fn callback_button(ctx: &Ctx, telegram_id: i64, key: &str, data: &str) -> Button {
    let lang = user_language(&ctx.app, telegram_id).await;
    let (text, style) = with_language(lang, button_look(ctx, key, None)).await;
    Button::Callback {
        text,
        data: b64_encode(data.as_bytes()),
        style,
    }
}

pub async fn notify_reseller(
    ctx: &Ctx,
    telegram_id: i64,
    key: &str,
    with_panel_button: bool,
    values: &[(&str, String)],
) -> bool {
    let text = bot_text(ctx, telegram_id, key, values).await;
    send_text(ctx, telegram_id, key, &text, with_panel_button).await
}

pub async fn send_text(ctx: &Ctx, telegram_id: i64, key: &str, text: &str, with_panel_button: bool) -> bool {
    let lang = user_language(&ctx.app, telegram_id).await;
    let button = if with_panel_button {
        with_language(lang, open_panel_button(ctx)).await
    } else {
        None
    };
    let buttons = button.map(|button| vec![vec![button]]);
    match send_markdown(ctx, telegram_id, text, buttons).await {
        Ok(()) => true,
        Err(err) => {
            tracing::warn!("bot reseller notify failed user={telegram_id} key={key}: {err}");
            false
        }
    }
}

pub async fn log_event(ctx: &Ctx, log: LogText) {
    ctx.enqueue_log_text(LOG_TYPE_RESELLER, log).await;
}
