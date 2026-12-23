use pgb_core::Db;
use pgb_core::i18n::fa;
use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::panels::{
    default_renewal_settings, default_subscription_settings, parse_group_ids_value,
};
use pgb_domain::repo::services;
use pgb_panel::models::{AnyPayload, ConfigFormat, UserCreate, UserResponse};
use pgb_panel::{Credential, PanelClient, PanelResult};
use serde_json::{Map, Value};

use crate::payments::support::{py_str, truthy};

fn merged(raw: &Value, defaults: Map<String, Value>) -> Map<String, Value> {
    let mut out = defaults;
    if let Value::Object(map) = raw {
        for (key, value) in map {
            out.insert(key.clone(), value.clone());
        }
    }
    out
}

pub fn renewal_settings(panel: &Panels) -> Map<String, Value> {
    merged(&panel.renewal_settings, default_renewal_settings())
}

pub fn subscription_settings(panel: &Panels) -> Map<String, Value> {
    merged(&panel.subscription_settings, default_subscription_settings())
}

fn renewal_flag(panel: &Panels, key: &str) -> bool {
    renewal_settings(panel).get(key).is_some_and(truthy)
}

pub fn panel_webhook_notifications_enabled(panel: &Panels) -> bool {
    panel.kind().supports_webhook() && renewal_flag(panel, "webhook_notifications_enabled")
}

pub fn panel_renew_volume_remaining_mode(panel: &Panels) -> bool {
    renewal_flag(panel, "renew_volume_remaining_mode")
}

pub fn panel_renew_time_add_mode(panel: &Panels) -> bool {
    renewal_flag(panel, "renew_time_add_mode")
}

fn http() -> reqwest::Client {
    pgb_panel::shared_http_client().unwrap_or_default()
}

pub fn panel_client(panel: &Panels) -> PanelClient {
    PanelClient::new(
        panel.kind(),
        http(),
        &panel.base_url,
        Credential::from_token(panel.cookie.clone()),
    )
}

pub fn require_panel_userid(service: &Service) -> anyhow::Result<i64> {
    service
        .panel_userid
        .ok_or_else(|| anyhow::anyhow!(fa("api_services.panel_user_id_missing")))
}

pub fn resolve_panel_group_ids(panel: &Panels, groups: &[(i64, String)]) -> Vec<i64> {
    let defaults = parse_group_ids_value(
        subscription_settings(panel)
            .get("default_group_ids")
            .unwrap_or(&Value::Null),
    );
    let mut selected: Vec<i64> = defaults
        .into_iter()
        .filter(|id| groups.iter().any(|(group_id, _)| group_id == id))
        .collect();
    selected.sort_unstable();
    selected.dedup();
    if !selected.is_empty() {
        return selected;
    }
    groups.iter().map(|(id, _)| *id).collect()
}

fn link_mode(panel: &Panels) -> String {
    let mode = match subscription_settings(panel).get("link_mode") {
        Some(value) if truthy(value) => py_str(value),
        _ => "both".to_string(),
    };
    if ["both", "main", "tunnel"].contains(&mode.as_str()) {
        mode
    } else {
        "both".to_string()
    }
}

fn url_path_and_query(url: &str) -> String {
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let without_fragment = after_scheme.split('#').next().unwrap_or("");
    let (location, query) = match without_fragment.split_once('?') {
        Some((location, query)) => (location, query),
        None => (without_fragment, ""),
    };
    let path = location.find('/').map_or("", |index| &location[index..]);
    let path = if path.is_empty() { "/" } else { path };
    if query.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{query}")
    }
}

pub fn build_tunnel_subscription_url(subscription_url: &str, tunnel_base: Option<&str>) -> Option<String> {
    let tunnel_base = tunnel_base.filter(|base| !base.is_empty())?;
    let path = if subscription_url.starts_with("http") {
        url_path_and_query(subscription_url)
    } else if subscription_url.starts_with('/') {
        subscription_url.to_string()
    } else {
        format!("/{subscription_url}")
    };
    Some(format!("{}{path}", tunnel_base.trim_end_matches('/')))
}

pub fn format_subscription_links_for_message(
    panel: &Panels,
    subscription_url: &str,
    main_label: &str,
    tunnel_label: &str,
) -> (String, String) {
    let tunnel = build_tunnel_subscription_url(subscription_url, panel.tunnel_url.as_deref());
    let mode = link_mode(panel);
    if mode == "tunnel"
        && let Some(tunnel) = &tunnel
    {
        return (format!("{tunnel_label}:\n`{tunnel}`"), tunnel.clone());
    }
    let Some(tunnel) = tunnel.filter(|_| mode != "main") else {
        return (
            format!("{main_label}:\n`{subscription_url}`"),
            subscription_url.to_string(),
        );
    };
    (
        format!("{main_label}:\n`{subscription_url}`\n\n{tunnel_label}:\n`{tunnel}`"),
        subscription_url.to_string(),
    )
}

fn single_config_link_indexes(panel: &Panels) -> String {
    match subscription_settings(panel).get("single_config_link_indexes") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => py_str(other),
    }
}

pub fn parse_single_config_link_indexes(selection: &str) -> Option<Vec<usize>> {
    if selection.trim().is_empty() {
        return Some(Vec::new());
    }
    let mut indexes = std::collections::BTreeSet::new();
    for raw in selection.replace('،', ",").split(',') {
        let part = raw.trim().to_lowercase();
        if part.is_empty() {
            continue;
        }
        if ["*", "all", fa("panel_options.config_links_all_word")].contains(&part.as_str()) {
            return None;
        }
        let is_digits = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
        if let Some((start, end)) = part.split_once('-') {
            let (start, end) = (start.trim(), end.trim());
            if !is_digits(start) || !is_digits(end) {
                continue;
            }
            let (Ok(mut start), Ok(mut end)) = (start.parse::<usize>(), end.parse::<usize>()) else {
                continue;
            };
            if start == 0 || end == 0 {
                continue;
            }
            if start > end {
                std::mem::swap(&mut start, &mut end);
            }
            indexes.extend(start - 1..end);
            continue;
        }
        if is_digits(&part)
            && let Ok(index) = part.parse::<usize>()
            && index > 0
        {
            indexes.insert(index - 1);
        }
    }
    Some(indexes.into_iter().collect())
}

fn normalize_links(value: &Value) -> Vec<String> {
    match value {
        Value::Null => Vec::new(),
        Value::String(text) => text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect(),
        Value::Object(map) => ["links", "items", "data"]
            .iter()
            .find_map(|key| map.get(*key).filter(|v| truthy(v)))
            .map(normalize_links)
            .unwrap_or_default(),
        Value::Array(items) => items
            .iter()
            .map(|item| py_str(item).trim().to_string())
            .filter(|item| !item.is_empty())
            .collect(),
        other => {
            let text = py_str(other).trim().to_string();
            if text.is_empty() { Vec::new() } else { vec![text] }
        }
    }
}

pub async fn fetch_user_config_links(panel: &Panels, panel_userid: Option<i64>) -> Vec<String> {
    let Some(user_id) = panel_userid else {
        return Vec::new();
    };
    match panel_client(panel)
        .get_user_subscription_by_id(user_id, ConfigFormat::Links)
        .await
    {
        Ok(AnyPayload::Empty) => Vec::new(),
        Ok(AnyPayload::Text(text)) => normalize_links(&Value::String(text)),
        Ok(AnyPayload::Json(value)) => normalize_links(&value),
        Err(err) => {
            tracing::warn!(
                "Could not fetch config links for panel={} user={user_id}: {err}",
                panel.code
            );
            Vec::new()
        }
    }
}

fn url_hostname(link: &str) -> Option<String> {
    let (scheme, rest) = link.split_once(':')?;
    let mut chars = scheme.chars();
    let valid_scheme = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    let rest = rest.strip_prefix("//").filter(|_| valid_scheme)?;
    let netloc = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let hostinfo = netloc.rsplit_once('@').map_or(netloc, |(_, host)| host);
    let host = match hostinfo.split_once('[') {
        Some((_, bracketed)) => bracketed.split_once(']')?.0,
        None => hostinfo.split(':').next().unwrap_or_default(),
    };
    Some(host.to_lowercase()).filter(|host| !host.is_empty())
}

fn config_link_host(link: &str) -> String {
    let is_vmess = link
        .get(.."vmess://".len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("vmess://"));
    if !is_vmess {
        return url_hostname(link).unwrap_or_default();
    }
    let raw = link["vmess://".len()..].split('#').next().unwrap_or_default();
    let padded = format!("{raw}{}", "=".repeat((4 - raw.chars().count() % 4) % 4));
    let Some(decoded) = crate::pyval::b64_decode_lenient(&padded) else {
        return String::new();
    };
    let Ok(text) = std::str::from_utf8(&decoded) else {
        return String::new();
    };
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(data)) => data
            .get("add")
            .filter(|value| truthy(value))
            .map(py_str)
            .unwrap_or_default(),
        _ => String::new(),
    }
}

pub fn drop_placeholder_links(links: Vec<String>) -> Vec<String> {
    const PLACEHOLDER_HOSTS: [&str; 4] = ["0.0.0.0", "127.0.0.1", "::", "::1"];
    let real: Vec<String> = links
        .iter()
        .filter(|link| {
            let host = config_link_host(link);
            !PLACEHOLDER_HOSTS.contains(&host.trim_matches(['[', ']']))
        })
        .cloned()
        .collect();
    if real.is_empty() { links } else { real }
}

pub async fn fetch_menu_config_links(panel: &Panels, panel_userid: Option<i64>) -> Vec<String> {
    drop_placeholder_links(fetch_user_config_links(panel, panel_userid).await)
}

pub async fn get_selected_single_config_links_text(panel: &Panels, panel_userid: Option<i64>) -> String {
    let selection = single_config_link_indexes(panel);
    let selected = parse_single_config_link_indexes(&selection);
    if selected.as_ref().is_some_and(Vec::is_empty) || panel_userid.is_none() {
        return String::new();
    }
    let links = fetch_user_config_links(panel, panel_userid).await;
    let chosen: Vec<&String> = match &selected {
        None => links.iter().collect(),
        Some(indexes) => indexes.iter().filter_map(|index| links.get(*index)).collect(),
    };
    chosen
        .iter()
        .map(|link| format!("`{link}`"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_requested_user(user: &UserResponse, user_id: i64, data_limit: i64, expire: Option<i64>) -> bool {
    user.note.as_deref() == Some(user_id.to_string().as_str())
        && user.data_limit.unwrap_or(0) == data_limit
        && user.expire.as_ref().map_or(0, |value| value.timestamp()) == expire.unwrap_or(0)
}

// The panel may have created the user although its answer was lost.
pub async fn add_panel_user(
    db: &Db,
    client: &PanelClient,
    panel_code: i64,
    user_id: i64,
    new_user: &UserCreate,
) -> PanelResult<UserResponse> {
    let err = match client.add_user_for(user_id, new_user).await {
        Ok(user) => return Ok(user),
        Err(err) if err.status().is_some() => return Err(err),
        Err(err) => err,
    };
    let Ok(user) = client.get_user_by_username(&new_user.username).await else {
        return Err(err);
    };
    let expire = new_user.expire.as_ref().map(|value| value.timestamp());
    if !is_requested_user(&user, user_id, new_user.data_limit.unwrap_or(0), expire) {
        return Err(err);
    }
    match services::find_by_panel_user(db, panel_code, user.id, &user.username, user_id).await {
        Ok(None) => {
            tracing::warn!(
                "panel user {} was created although the call failed: {err}",
                user.id
            );
            Ok(user)
        }
        _ => Err(err),
    }
}
