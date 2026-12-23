use pgb_domain::models::{Panels, Plan};
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::bot_texts::{get_text, panel_locations_text_key};
use pgb_panel::PanelResult;
use serde_json::Value;

use super::panel_settings::{
    LOCATIONS_MODE_HIDDEN, LOCATIONS_MODE_MANUAL, panel_locations_mode, panel_node_prefixes,
    panel_show_prefixes_in_locations, subscription_settings,
};
use crate::Ctx;
use crate::panels::nodes::fetch_node_names;
use crate::payments::support::py_str;

const LOCATIONS_SEPARATOR: &str = " ⌁ ";
const LOCATIONS_TEXT_LANG: &str = "fa";
const LOCATIONS_MAX_ITEMS: usize = 50;
const LOCATION_MAX_LENGTH: usize = 48;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocationsBlock {
    pub text: String,
    pub custom: bool,
}

fn parse_locations_value(raw: &Value) -> Vec<String> {
    let parts: Vec<String> = match raw {
        Value::String(text) => text
            .replace(['\u{060c}', ','], "\n")
            .split('\n')
            .map(str::to_string)
            .collect(),
        Value::Array(items) => items.iter().map(py_str).collect(),
        _ => return Vec::new(),
    };
    let mut result: Vec<String> = Vec::new();
    for part in parts {
        let joined = part
            .split(|ch: char| ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch))
            .filter(|piece| !piece.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let cut: String = joined.chars().take(LOCATION_MAX_LENGTH).collect();
        let item = py_strip(&cut).to_string();
        if !item.is_empty() && !result.contains(&item) {
            result.push(item);
        }
        if result.len() >= LOCATIONS_MAX_ITEMS {
            break;
        }
    }
    result
}

async fn manual_locations_text(ctx: &Ctx, panel: &Panels) -> String {
    let key = panel_locations_text_key(panel.code);
    if let Some(text) = get_text(&ctx.app.db, &key, Some(LOCATIONS_TEXT_LANG)).await {
        return text;
    }
    parse_locations_value(
        subscription_settings(panel)
            .get("locations")
            .unwrap_or(&Value::Null),
    )
    .join("\n")
}

pub fn format_node_name_for_display(node_name: &str, panel: &Panels) -> String {
    if panel_show_prefixes_in_locations(panel) {
        return node_name.to_string();
    }
    for prefix in panel_node_prefixes(panel) {
        if let Some(rest) = node_name.strip_prefix(prefix.as_str()) {
            return rest.trim().to_string();
        }
    }
    node_name.to_string()
}

fn allowed_node_prefixes(plan: &Plan, panel_prefixes: &[String]) -> Vec<String> {
    let unlimited = plan.plan_type == "unlimited_volume"
        || (plan.plan_type == "volume" && plan.data_limit_reset_strategy != "no_reset");
    let mut allowed: Vec<String> = if unlimited {
        vec!["UL -".into(), "HYB -".into()]
    } else {
        vec!["LT -".into(), "HYB -".into()]
    };
    let defaults = ["LT -", "HYB -", "UL -"];
    allowed.extend(
        panel_prefixes
            .iter()
            .filter(|prefix| !defaults.contains(&prefix.as_str()))
            .cloned(),
    );
    allowed
}

async fn fetch_node_locations(ctx: &Ctx, panel: &Panels, plan: &Plan) -> PanelResult<Vec<String>> {
    let nodes = fetch_node_names(ctx, panel).await?;
    let panel_prefixes = panel_node_prefixes(panel);
    let names = nodes.iter().map(String::as_str);
    let filtered: Vec<&str> = if panel_prefixes.is_empty() {
        names.collect()
    } else {
        let allowed = allowed_node_prefixes(plan, &panel_prefixes);
        names
            .filter(|name| {
                allowed
                    .iter()
                    .any(|prefix| name.starts_with(prefix.as_str()) && panel_prefixes.contains(prefix))
            })
            .collect()
    };
    Ok(filtered
        .into_iter()
        .filter(|name| !name.is_empty())
        .map(|name| format_node_name_for_display(name, panel))
        .collect())
}

pub async fn resolve_plan_locations(
    ctx: &Ctx,
    panel: &Panels,
    plan: &Plan,
) -> anyhow::Result<Option<LocationsBlock>> {
    let mode = panel_locations_mode(panel);
    if mode == LOCATIONS_MODE_HIDDEN {
        return Ok(None);
    }
    if mode == LOCATIONS_MODE_MANUAL {
        let manual = manual_locations_text(ctx, panel).await;
        let manual = manual.trim();
        if !manual.is_empty() {
            return Ok(Some(LocationsBlock {
                text: manual.to_string(),
                custom: true,
            }));
        }
    }
    match fetch_node_locations(ctx, panel, plan).await {
        Ok(locations) if locations.is_empty() => Ok(None),
        Ok(locations) => Ok(Some(LocationsBlock {
            text: locations.join(LOCATIONS_SEPARATOR),
            custom: false,
        })),
        Err(err) if err.status() == Some(403) => {
            tracing::warn!(
                "panel code={} does not let its admin read nodes; plan locations are hidden",
                panel.code
            );
            Ok(None)
        }
        Err(err) => Err(err.into()),
    }
}

fn plain_location(text: &str) -> String {
    match pgb_telegram::format::custom::parse(text) {
        Ok((plain, _)) => plain.trim().to_string(),
        Err(_) => text.to_string(),
    }
}

pub fn location_lines(block: Option<&LocationsBlock>) -> Vec<String> {
    let Some(block) = block else {
        return Vec::new();
    };
    plain_location(&block.text)
        .split('\n')
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}
