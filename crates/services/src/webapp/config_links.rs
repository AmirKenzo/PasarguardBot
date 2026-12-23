use pgb_core::i18n::fa;
use pgb_domain::models::{Panels, Service};
use serde_json::Value;

use super::user_error;
use crate::billing::panel_tools::{drop_placeholder_links, fetch_menu_config_links, panel_client};
use crate::payments::support::py_str;

fn safe_display_text(value: &str) -> String {
    value.trim().to_string()
}

fn percent_decode_lossy(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(hex) = bytes.get(index + 1..index + 3)
            && hex.iter().all(u8::is_ascii_hexdigit)
            && let Ok(hex) = std::str::from_utf8(hex)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

pub fn telegram_proxy_open_url(link: &str) -> Option<String> {
    let text = link.trim();
    if ["tg://proxy?", "tg://socks?"]
        .iter()
        .any(|prefix| starts_with_ignore_case(text, prefix))
    {
        return Some(format!("https://t.me/{}", &text["tg://".len()..]));
    }
    if ["tg://webproxy?", "https://t.me/proxy?", "https://t.me/socks?"]
        .iter()
        .any(|prefix| starts_with_ignore_case(text, prefix))
    {
        return Some(text.to_string());
    }
    None
}

fn query_first_value(link: &str, key: &str) -> String {
    let query = link
        .split('#')
        .next()
        .unwrap_or_default()
        .split_once('?')
        .map_or("", |(_, query)| query);
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| {
            (
                percent_decode_lossy(&name.replace('+', " ")),
                percent_decode_lossy(&value.replace('+', " ")),
            )
        })
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
        .unwrap_or_default()
}

pub fn config_link_display_name(link: &str, index: usize) -> String {
    if let Some((_, raw)) = link.rsplit_once('#') {
        let name = percent_decode_lossy(raw);
        let name = name.trim();
        if !name.is_empty() {
            return safe_display_text(name);
        }
    }
    if telegram_proxy_open_url(link).is_some() {
        let server = query_first_value(link, "server");
        let port = query_first_value(link, "port");
        let target = if !server.is_empty() && !port.is_empty() {
            format!("{server}:{port}")
        } else {
            server
        };
        return if target.is_empty() {
            "Telegram Proxy".to_string()
        } else {
            safe_display_text(&format!("Telegram Proxy ({target})"))
        };
    }
    format!("Config {}", index + 1)
}

fn display_links<'a>(links: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    links
        .into_iter()
        .map(safe_display_text)
        .filter(|link| !link.is_empty())
        .collect()
}

pub async fn fetch_service_config_links(service: &Service, panel: &Panels) -> anyhow::Result<Vec<String>> {
    let client = panel_client(panel);
    let mut panel_userid = service.panel_userid;
    if panel_userid.is_none() {
        match client.get_user_by_username(&service.username).await {
            Ok(user) => panel_userid = Some(user.id),
            Err(err) => tracing::warn!(
                "Could not resolve panel user by username panel={} service={}: {err}",
                panel.code,
                service.code
            ),
        }
    }
    let Some(panel_userid) = panel_userid else {
        return Err(user_error(fa("webapp_purchase.panel_user_id_not_found")));
    };

    let links = fetch_menu_config_links(panel, Some(panel_userid)).await;
    if !links.is_empty() {
        return Ok(display_links(links.iter().map(String::as_str)));
    }

    match client.get_user_by_id(panel_userid).await {
        Ok(user) => {
            if let Some(Value::Array(raw)) = user.extra.get("links")
                && !raw.is_empty()
            {
                let texts = drop_placeholder_links(raw.iter().map(py_str).collect());
                return Ok(display_links(texts.iter().map(String::as_str)));
            }
        }
        Err(err) => tracing::warn!(
            "Fallback user.links failed panel={} user={panel_userid}: {err}",
            panel.code
        ),
    }
    Ok(Vec::new())
}
