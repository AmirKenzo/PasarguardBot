use pgb_core::i18n::tr;
use pgb_domain::models::Panels;

pub use crate::billing::panel_tools::{build_tunnel_subscription_url, format_subscription_links_for_message};
use crate::payments::support::{py_str, truthy};
use crate::webapp::panel_settings::subscription_settings;

pub fn resolve_subscription_link_mode(panel: &Panels) -> String {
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

pub fn resolve_subscription_display_urls(
    panel: &Panels,
    subscription_url: &str,
    tunnel_subscription_url: Option<&str>,
) -> (String, String, String) {
    let mode = resolve_subscription_link_mode(panel);
    let tunnel = tunnel_subscription_url.filter(|url| !url.is_empty());
    if mode == "tunnel"
        && let Some(tunnel) = tunnel
    {
        return (tunnel.to_string(), String::new(), tunnel.to_string());
    }
    if mode == "main" {
        return (
            subscription_url.to_string(),
            String::new(),
            subscription_url.to_string(),
        );
    }
    let tunnel_text = tunnel
        .map(|tunnel| tr("subscription_links.tunnel", &[("url", &tunnel)]))
        .unwrap_or_default();
    (
        subscription_url.to_string(),
        tunnel_text,
        subscription_url.to_string(),
    )
}
