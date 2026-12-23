use pgb_core::i18n::tr;
use pgb_core::send_queue::ButtonStyle;
use pgb_telegram::TgError;

use crate::framework::{EventCommon, MessageEvent};

use crate::keyboards::common::styled_webview_button;
use crate::keyboards::markup::InlineRows;

const MINIAPP_NOT_CONFIGURED: &str = "miniapp.not_configured";

const MINIAPP_NEEDS_HTTPS: &str = "miniapp.needs_https";

const MINIAPP_REJECTED: &str = "miniapp.rejected";

pub fn miniapp_url(webapp_url: &str, panel: bool) -> String {
    if panel {
        format!("{}?panel=1", webapp_url.trim_end_matches('/'))
    } else {
        webapp_url.to_string()
    }
}

pub fn miniapp_deeplink(webapp_url: &str, path: &str) -> String {
    let separator = if webapp_url.contains('?') { "&" } else { "?" };
    format!("{webapp_url}{separator}open={}", quote_path(path))
}

fn quote_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn miniapp_ready(webapp_url: &str) -> bool {
    webapp_url.starts_with("https://")
}

#[derive(Debug, Clone, PartialEq)]
pub enum MiniappLauncher {
    Launch { intro: String, buttons: InlineRows },
    Unavailable(&'static str),
}

pub fn miniapp_launcher(
    webapp_url: &str,
    label: &str,
    intro: &str,
    panel: bool,
    style: Option<ButtonStyle>,
) -> MiniappLauncher {
    if webapp_url.is_empty() {
        return MiniappLauncher::Unavailable(MINIAPP_NOT_CONFIGURED);
    }
    if !miniapp_ready(webapp_url) {
        return MiniappLauncher::Unavailable(MINIAPP_NEEDS_HTTPS);
    }
    MiniappLauncher::Launch {
        intro: intro.to_string(),
        buttons: vec![vec![styled_webview_button(
            label,
            miniapp_url(webapp_url, panel),
            style,
        )]],
    }
}

pub async fn send_miniapp_launcher(
    event: &MessageEvent,
    label: &str,
    intro: &str,
    panel: bool,
    style: Option<ButtonStyle>,
) -> Result<bool, TgError> {
    let webapp_url = event.ctx().app.config.webapp_url.clone();
    match miniapp_launcher(&webapp_url, label, intro, panel, style) {
        MiniappLauncher::Unavailable(text) => {
            event.reply(tr(text, &[])).await?;
            Ok(false)
        }
        MiniappLauncher::Launch { intro, buttons } => match event.reply(intro).buttons(buttons).await {
            Ok(_) => Ok(true),
            Err(err) if err.rpc_name() == Some("BUTTON_URL_INVALID") => {
                event.reply(tr(MINIAPP_REJECTED, &[])).await?;
                Ok(false)
            }
            Err(err) => Err(err),
        },
    }
}
