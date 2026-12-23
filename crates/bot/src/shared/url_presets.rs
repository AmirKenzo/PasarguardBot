use pgb_core::i18n::tr;
use pgb_telegram::TelegramClient;

use crate::shared::start_params::{
    MAIN_START_PARAMS, get_documented_param_order, get_documented_start_params,
};

fn documented(key: &str) -> Option<(String, String)> {
    get_documented_start_params()
        .into_iter()
        .find(|(param, _)| param == key)
        .map(|(_, doc)| doc)
}

pub async fn get_bot_username(client: &TelegramClient) -> String {
    match client.get_me().await {
        Ok(me) => me
            .username
            .filter(|username| !username.is_empty())
            .unwrap_or_else(|| "bott".into()),
        Err(_) => "bott".into(),
    }
}

pub fn build_preset_url(bot_username: &str, preset_key: &str) -> String {
    format!("https://t.me/{bot_username}?start={preset_key}")
}

fn preset_line(bot_username: &str, key: &str) -> String {
    let (label, desc) = documented(key).unwrap_or_default();
    format!(
        "**{label}** — {desc}\n`{}`\n",
        build_preset_url(bot_username, key)
    )
}

pub fn format_admin_links_message(bot_username: &str) -> String {
    let mut lines = vec![tr("start_links.title", &[])];

    lines.push(tr("start_links.main_section", &[]));
    for key in MAIN_START_PARAMS {
        lines.push(preset_line(bot_username, key));
    }

    let app_keys: Vec<String> = get_documented_param_order()
        .into_iter()
        .filter(|key| !MAIN_START_PARAMS.contains(&key.as_str()))
        .collect();
    if !app_keys.is_empty() {
        lines.push(tr("start_links.apps_section", &[]));
        for key in &app_keys {
            lines.push(preset_line(bot_username, key));
        }
    }

    lines.push(tr("start_links.unknown_note", &[]));
    lines.push(tr("start_links.usage_note", &[]));
    lines.join("\n")
}
