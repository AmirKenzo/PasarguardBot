use std::collections::HashMap;

use pgb_domain::db::json_truthy;
use pgb_domain::models::{Panels, Settings};
use pgb_domain::repo::{bot_reseller, panels, settings};
use pgb_domain::settings::{section_defaults, section_for_key};
use serde_json::Value;

use super::catalog::home_button_keys;
use crate::Ctx;

const MINIAPP_MODE_OFF: &str = "off";
const MINIAPP_MODE_ONLY: &str = "only";
const MINIAPP_MODE_BUTTON: &str = "button";
const MINIAPP_MODES: [&str; 3] = [MINIAPP_MODE_OFF, MINIAPP_MODE_ONLY, MINIAPP_MODE_BUTTON];

fn setting_flag(setting: Option<&Settings>, key: &str, default: bool) -> bool {
    match setting {
        Some(setting) => setting.get(key).map_or(default, |value| json_truthy(&value)),
        None => default,
    }
}

fn panel_flag(panel: &Panels, column: &Value, key: &str, default: bool) -> bool {
    if !panel.enable.unwrap_or(false) {
        return false;
    }
    match column {
        Value::Object(map) => map.get(key).map_or(default, json_truthy),
        _ => default,
    }
}

fn panel_reseller_sale_enabled(panel: &Panels) -> bool {
    let sales = panel
        .feature_settings
        .get("sales")
        .cloned()
        .unwrap_or(Value::Null);
    panel.kind().supports_resellers() && panel_flag(panel, &sales, "reseller_enabled", true)
}

fn panel_test_enabled(panel: &Panels) -> bool {
    panel_flag(panel, &panel.test_settings, "enabled", false)
}

fn trial_offered(setting: Option<&Settings>, all_panels: &[Panels]) -> bool {
    if !setting_flag(setting, "test_mode", false) {
        return false;
    }
    if all_panels.iter().any(panel_test_enabled) {
        return true;
    }
    let legacy = setting.and_then(|s| s.get_i64("test_panel_id")).unwrap_or(0);
    legacy != 0
        && all_panels
            .iter()
            .any(|panel| panel.code == legacy && panel.enable.unwrap_or(false))
}

fn miniapp_mode(ctx: &Ctx, setting: Option<&Settings>) -> &'static str {
    if !ctx.app.config.webapp_url.starts_with("https://") {
        return MINIAPP_MODE_OFF;
    }
    let Some(setting) = setting else {
        return MINIAPP_MODE_OFF;
    };
    let stored = match setting.get("miniapp_mode") {
        Some(Value::String(text)) if !text.is_empty() => text,
        _ => MINIAPP_MODE_OFF.to_string(),
    };
    let mode = MINIAPP_MODES
        .iter()
        .copied()
        .find(|mode| *mode == stored)
        .unwrap_or(MINIAPP_MODE_OFF);
    if mode == MINIAPP_MODE_OFF && setting.flag("miniapp_only_mode") {
        return MINIAPP_MODE_ONLY;
    }
    mode
}

fn home_menu_enabled(setting: Option<&Settings>, key: &str) -> bool {
    let default = section_for_key(key)
        .and_then(|section| section_defaults(section).get(key).map(json_truthy))
        .unwrap_or(true);
    setting_flag(setting, key, default)
}

pub async fn home_button_conditions(ctx: &Ctx) -> anyhow::Result<HashMap<String, String>> {
    let db = &ctx.app.db;
    let setting = settings::get_settings(db).await;
    let setting = setting.as_deref();
    let all_panels = panels::get_all_panels(db).await?;
    let shop_sale = all_panels.iter().any(panels::panel_shop_sale_enabled);
    let bot_reseller_open = setting_flag(setting, "sale_mode", false)
        && setting_flag(setting, "bot_reseller_sale_mode", true)
        && bot_reseller::has_sale_services(db).await?;
    let reseller_sale = (setting_flag(setting, "reseller_sale_mode", false)
        && all_panels.iter().any(panel_reseller_sale_enabled))
        || bot_reseller_open;
    let trial_ready = trial_offered(setting, &all_panels);
    let gate = |ok: bool, reason: &str| {
        if ok { String::new() } else { reason.to_string() }
    };

    let mode = miniapp_mode(ctx, setting);
    if mode == MINIAPP_MODE_ONLY {
        let mut conditions: HashMap<String, String> = home_button_keys()
            .map(|key| (key.to_string(), "miniapp_only".to_string()))
            .collect();
        conditions.insert("bt.menu_admin_panel".into(), String::new());
        conditions.insert("bt.menu_miniapp".into(), String::new());
        return Ok(conditions);
    }
    let entries = [
        ("bt.menu_get_trial", gate(trial_ready, "trial_off")),
        ("bt.menu_my_services", gate(shop_sale, "no_shop_panel")),
        ("bt.menu_buy_service", gate(shop_sale, "no_shop_panel")),
        ("bt.menu_my_resellers", gate(reseller_sale, "reseller_sale_off")),
        ("bt.menu_buy_reseller", gate(reseller_sale, "reseller_sale_off")),
        (
            "bt.menu_profile",
            gate(home_menu_enabled(setting, "profile_mode"), "setting_off"),
        ),
        ("bt.menu_add_balance", String::new()),
        (
            "bt.menu_support",
            gate(home_menu_enabled(setting, "support_mode"), "setting_off"),
        ),
        (
            "bt.menu_uptime",
            gate(!ctx.app.config.disable_uptime_buttons, "uptime_disabled"),
        ),
        (
            "bt.menu_help",
            gate(home_menu_enabled(setting, "help_mode"), "setting_off"),
        ),
        (
            "bt.menu_advanced_settings",
            gate(
                home_menu_enabled(setting, "advanced_settings_mode"),
                "setting_off",
            ),
        ),
        ("bt.menu_admin_panel", String::new()),
        (
            "bt.menu_miniapp",
            gate(mode == MINIAPP_MODE_BUTTON, "miniapp_off"),
        ),
    ];
    Ok(entries
        .into_iter()
        .map(|(key, reason)| (key.to_string(), reason))
        .collect())
}
