use pgb_core::i18n::tr;
use std::collections::HashMap;

use pgb_core::i18n::with_language;
use pgb_core::send_queue::ButtonStyle;
use pgb_domain::db::json_truthy;
use pgb_domain::language::user_language;
use pgb_domain::models::Settings;
use pgb_domain::repo::{bot_reseller, keyboards, settings, user};
use pgb_services::Ctx;
use pgb_services::panels::free_trial::{admin_unlimited_trial, trial_panels};
use pgb_services::theme::catalog::current_home_layout;
use pgb_services::theme::home_button_conditions;
use serde_json::Value;

use super::common::{
    keyboard_button_config, styled_callback_button, styled_reply_button, styled_simple_webview_button,
    styled_webview_button,
};
use super::markup::{InlineButton, Markup, ReplyButton, ReplyKeyboard};
use super::registry::button_default_or_key;
use crate::shared::utils::miniapp::{miniapp_ready, miniapp_url};

const HOME_BUTTON_SPECS: [(&str, Option<&str>, Option<i64>); 13] = [
    ("bt.menu_my_services", Some("primary"), Some(5895443668663275064)),
    ("bt.menu_get_trial", None, None),
    ("bt.menu_buy_service", Some("success"), Some(5373052667671093676)),
    ("bt.menu_profile", None, None),
    ("bt.menu_add_balance", None, None),
    ("bt.menu_support", None, None),
    ("bt.menu_uptime", None, None),
    ("bt.menu_help", None, None),
    ("bt.menu_advanced_settings", None, None),
    ("bt.menu_admin_panel", None, None),
    ("bt.menu_buy_reseller", Some("success"), None),
    ("bt.menu_my_resellers", Some("primary"), None),
    ("bt.menu_miniapp", Some("primary"), None),
];

const INLINE_CALLBACK_KEYS: [(&str, &str); 11] = [
    ("bt.menu_get_trial", "trial"),
    ("bt.menu_my_services", "services"),
    ("bt.menu_buy_service", "buy_service"),
    ("bt.menu_my_resellers", "my_resellers"),
    ("bt.menu_buy_reseller", "buy_reseller"),
    ("bt.menu_profile", "profile"),
    ("bt.menu_add_balance", "add_balance"),
    ("bt.menu_support", "support"),
    ("bt.menu_help", "help"),
    ("bt.menu_advanced_settings", "advanced_settings"),
    ("bt.menu_admin_panel", "admin_panel"),
];

pub const MINIAPP_MODE_OFF: &str = "off";
pub const MINIAPP_MODE_ONLY: &str = "only";
pub const MINIAPP_MODE_BUTTON: &str = "button";
pub const MINIAPP_MODES: [&str; 3] = [MINIAPP_MODE_OFF, MINIAPP_MODE_ONLY, MINIAPP_MODE_BUTTON];

pub fn home_back_button() -> InlineButton {
    styled_callback_button(tr("home.back_button", &[]), "home.back", None)
}

pub fn stored_miniapp_mode(setting: Option<&Settings>) -> &'static str {
    let Some(setting) = setting else {
        return MINIAPP_MODE_OFF;
    };
    let stored = match setting.get("miniapp_mode") {
        Some(Value::String(text)) if !text.is_empty() => text,
        Some(value) if json_truthy(&value) => value.to_string(),
        _ => MINIAPP_MODE_OFF.to_string(),
    };
    let mode = MINIAPP_MODES
        .into_iter()
        .find(|mode| *mode == stored)
        .unwrap_or(MINIAPP_MODE_OFF);
    // Installs from before the three-way mode only have the old on/off switch.
    if mode == MINIAPP_MODE_OFF && setting.flag("miniapp_only_mode") {
        return MINIAPP_MODE_ONLY;
    }
    mode
}

pub fn miniapp_mode(ctx: &Ctx, setting: Option<&Settings>) -> &'static str {
    if miniapp_ready(&ctx.app.config.webapp_url) {
        stored_miniapp_mode(setting)
    } else {
        MINIAPP_MODE_OFF
    }
}

pub fn miniapp_only_active(ctx: &Ctx, setting: Option<&Settings>) -> bool {
    miniapp_mode(ctx, setting) == MINIAPP_MODE_ONLY
}

enum HomeWidget {
    Inline(InlineButton),
    Reply(ReplyButton),
}

pub async fn bhome_buttons(ctx: &Ctx, user_id: i64) -> anyhow::Result<Markup> {
    let lang = user_language(&ctx.app, user_id).await;
    with_language(lang, build_home(ctx, user_id)).await
}

async fn build_home(ctx: &Ctx, user_id: i64) -> anyhow::Result<Markup> {
    let db = &ctx.app.db;
    let config = &ctx.app.config;
    let mut configs: HashMap<&str, (String, Option<ButtonStyle>)> = HashMap::new();
    for (key, style, icon) in HOME_BUTTON_SPECS {
        let default = button_default_or_key(&ctx.app.i18n, key);
        configs.insert(key, keyboard_button_config(db, key, default, style, icon).await);
    }

    let (user_data, setting) = tokio::join!(user::read_user(db, user_id), settings::get_settings(db));
    let user_data = user_data?;
    let setting = setting.as_deref();
    let inline_mode = setting.is_some_and(|s| s.flag("home_menu_inline_mode"));
    let is_admin = config.admin_ids.contains(&user_id);

    if miniapp_only_active(ctx, setting) {
        // The bot's own menu is gone: one inline web-view button, the kind that hands the
        // mini app a signed Telegram login.
        let (text, style) = configs["bt.menu_miniapp"].clone();
        let mut rows = vec![vec![styled_webview_button(
            text,
            miniapp_url(&config.webapp_url, false),
            style,
        )]];
        if is_admin {
            let (text, style) = configs["bt.menu_admin_panel"].clone();
            rows.push(vec![styled_callback_button(text, "home.admin_panel", style)]);
        }
        return Ok(Markup::Inline(rows));
    }

    let conditions = home_button_conditions(ctx).await?;
    let mut visible: HashMap<String, bool> = conditions
        .into_iter()
        .map(|(key, reason)| (key, reason.is_empty()))
        .collect();
    let trial_visible = if admin_unlimited_trial(ctx, user_id, setting) {
        !trial_panels(ctx, setting).await?.is_empty()
    } else {
        visible.get("bt.menu_get_trial").copied().unwrap_or(false)
            && user_data.as_ref().is_some_and(|u| u.tested == Some(false))
    };
    visible.insert("bt.menu_get_trial".into(), trial_visible);
    visible.insert("bt.menu_admin_panel".into(), is_admin);
    if !visible.get("bt.menu_my_resellers").copied().unwrap_or(false)
        && bot_reseller::has_approved_grant(db, user_id).await?
    {
        visible.insert("bt.menu_my_resellers".into(), true);
    }

    let widget = |key: &str| -> HomeWidget {
        let (text, style) = configs[key].clone();
        if key == "bt.menu_uptime" {
            return HomeWidget::Reply(styled_simple_webview_button(
                text,
                config.link_uptime_buttons.clone(),
                style,
            ));
        }
        if !inline_mode {
            return HomeWidget::Reply(styled_reply_button(text, style));
        }
        if key == "bt.menu_miniapp" {
            return HomeWidget::Inline(styled_webview_button(
                text,
                miniapp_url(&config.webapp_url, false),
                style,
            ));
        }
        let suffix = INLINE_CALLBACK_KEYS
            .iter()
            .find(|(k, _)| *k == key)
            .map_or("", |(_, suffix)| suffix);
        HomeWidget::Inline(styled_callback_button(text, format!("home.{suffix}"), style))
    };

    let layout = keyboards::get_home_layout(db).await;
    let hidden = keyboards::get_hidden_keys(db).await;
    let mut inline_rows = Vec::new();
    let mut reply_rows = Vec::new();
    for row_keys in current_home_layout(&layout) {
        let mut inline_row = Vec::new();
        let mut reply_row = Vec::new();
        for key in &row_keys {
            let shown = !hidden.contains(key)
                && visible.get(key).copied().unwrap_or(false)
                && configs.contains_key(key.as_str());
            if !shown {
                continue;
            }
            match widget(key) {
                HomeWidget::Inline(button) => inline_row.push(button),
                HomeWidget::Reply(button) => reply_row.push(button),
            }
        }
        if !inline_row.is_empty() {
            inline_rows.push(inline_row);
        }
        if !reply_row.is_empty() {
            reply_rows.push(reply_row);
        }
    }

    if inline_mode {
        // The uptime web app is a reply-keyboard button; Telegram cannot mix it with inline ones.
        if !reply_rows.is_empty() && !inline_rows.is_empty() {
            anyhow::bail!("You cannot mix inline with normal buttons");
        }
        if !reply_rows.is_empty() {
            return Ok(Markup::Reply(ReplyKeyboard {
                rows: reply_rows,
                resize: false,
            }));
        }
        return Ok(Markup::Inline(inline_rows));
    }
    Ok(Markup::Reply(ReplyKeyboard::resized(reply_rows)))
}

struct BotHomeMarkup;

#[async_trait::async_trait]
impl pgb_services::billing::home_markup::HomeMarkupProvider for BotHomeMarkup {
    async fn home_markup(
        &self,
        ctx: &Ctx,
        user_id: i64,
    ) -> anyhow::Result<grammers_tl_types::enums::ReplyMarkup> {
        Ok(bhome_buttons(ctx, user_id).await?.to_tl())
    }
}

pub fn install_home_markup_provider() {
    pgb_services::billing::home_markup::set_home_markup_provider(std::sync::Arc::new(BotHomeMarkup));
}
