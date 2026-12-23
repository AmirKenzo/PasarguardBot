use pgb_core::i18n::tr;
use pgb_domain::models::Settings;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::settings as settings_repo;
use pgb_services::Ctx;
use pgb_services::payments::ir_gateways::{PROVIDERS, Provider, is_ready, is_sandbox, panel, setting_int};
use pgb_services::payments::support::truthy;
use serde_json::{Map, Value};

use crate::framework::CallbackEvent;
use crate::keyboards::markup::{InlineButton, InlineRows};

pub const MENU: &str = "irgw_admin";
pub const PREFIX: &str = "irgw_admin:";
pub const KEY_DATA: &str = "irgw_admin_key";
pub const MIN_DATA: &str = "irgw_admin_min";

pub const STEP_MERCHANT: &str = "irgw_set_merchant";
pub const STEP_MIN: &str = "irgw_set_min";
pub const STEP_MAX: &str = "irgw_set_max";
pub const STEP_BONUS: &str = "irgw_set_bonus";
pub const STEPS: [&str; 4] = [STEP_MERCHANT, STEP_MIN, STEP_MAX, STEP_BONUS];

pub const MIN_DEPOSIT: i64 = 1000;
pub const SETTINGS_STEP: &str = "SettingsCardToCard";

pub fn flag(values: &Map<String, Value>, key: &str) -> bool {
    values.get(key).is_some_and(truthy)
}

fn status_icon(ctx: &Ctx, settings: &Settings, key: &str) -> &'static str {
    if is_ready(ctx, settings, key) {
        if is_sandbox(settings, key) { "🧪" } else { "✅" }
    } else {
        "❌"
    }
}

pub fn list_buttons(ctx: &Ctx, settings: &Settings) -> InlineRows {
    let mut rows: InlineRows = PROVIDERS
        .iter()
        .map(|provider| {
            let key = provider.key();
            vec![InlineButton::inline(
                format!(
                    "{} {} {}",
                    status_icon(ctx, settings, key),
                    provider.emoji(),
                    provider.title()
                ),
                format!("{PREFIX}{key}"),
            )]
        })
        .collect();
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        "BackTOSettingsCardToCard",
    )]);
    rows
}

pub fn menu_text(ctx: &Ctx, settings: &Settings, provider: Provider) -> String {
    let key = provider.key();
    let values = panel::gateway_values(settings, key);
    let sandbox = flag(&values, "sandbox");
    let hook = panel::callback_url(&ctx.app.config.webapp_url, key);
    let merchant = panel::stored_merchant(settings, key);
    let masked = panel::mask_merchant(&merchant);
    let masked = if masked.is_empty() {
        tr("admin_ir_gateways.merchant_not_set", &[])
    } else {
        masked
    };
    let hook_line = match hook {
        Some(hook) => format!("<code>{hook}</code>"),
        None => tr("admin_ir_gateways.webhook_url_missing", &[]),
    };
    let status = if flag(&values, "enabled") {
        tr("admin_ir_gateways.status_active", &[])
    } else {
        tr("admin_ir_gateways.status_inactive", &[])
    };
    let mode = if sandbox {
        tr("admin_ir_gateways.mode_test", &[])
    } else {
        tr("admin_ir_gateways.mode_live", &[])
    };
    let bonus_mark = if flag(&values, "bonus_enabled") {
        "✅"
    } else {
        "❌"
    };
    tr(
        "admin_ir_gateways.menu",
        &[
            ("emoji", &provider.emoji()),
            ("title", &provider.title()),
            ("status", &status),
            ("mode", &mode),
            ("merchant", &masked),
            ("min_amount", &fmt_int_commas(setting_int(&values, "deposit_min"))),
            ("max_amount", &fmt_int_commas(setting_int(&values, "deposit_max"))),
            ("bonus_percent", &setting_int(&values, "bonus_percent")),
            ("bonus_mark", &bonus_mark),
            ("callback", &hook_line),
            ("sandbox_hint", &panel::sandbox_hint(provider)),
            ("merchant_hint", &panel::merchant_hint(provider)),
        ],
    )
}

pub fn menu_buttons(settings: &Settings, provider: Provider) -> InlineRows {
    let values = panel::gateway_values(settings, provider.key());
    let prefix = format!("{PREFIX}{}:", provider.key());
    let bonus = if flag(&values, "bonus_enabled") {
        "✅"
    } else {
        "❌"
    };
    let mode = if flag(&values, "sandbox") {
        tr("admin_ir_gateways.mode_button_test", &[])
    } else {
        tr("admin_ir_gateways.mode_button_live", &[])
    };
    vec![
        vec![InlineButton::inline(
            if flag(&values, "enabled") {
                tr("admin_ir_gateways.turn_off_button", &[])
            } else {
                tr("admin_ir_gateways.turn_on_button", &[])
            },
            format!("{prefix}toggle"),
        )],
        vec![InlineButton::inline(
            tr("admin_ir_gateways.mode_button", &[("mode", &mode)]),
            format!("{prefix}sandbox"),
        )],
        vec![InlineButton::inline(
            tr("admin_ir_gateways.merchant_button", &[]),
            format!("{prefix}merchant"),
        )],
        vec![InlineButton::inline(
            tr("admin_ir_gateways.test_connection_button", &[]),
            format!("{prefix}test"),
        )],
        vec![InlineButton::inline(
            tr("admin_ir_gateways.limits_button", &[]),
            format!("{prefix}limits"),
        )],
        vec![
            InlineButton::inline(
                tr("admin_ir_gateways.bonus_button", &[("mark", &bonus)]),
                format!("{prefix}bonus"),
            ),
            InlineButton::inline(
                tr("admin_ir_gateways.bonus_percent_button", &[]),
                format!("{prefix}bonus_percent"),
            ),
        ],
        vec![InlineButton::inline(tr("common.back", &[]), MENU)],
    ]
}

pub fn back_row(key: &str) -> InlineRows {
    vec![vec![InlineButton::inline(
        tr("common.back", &[]),
        format!("{PREFIX}{key}"),
    )]]
}

pub async fn save(ctx: &Ctx, settings: &Settings, key: &str, changes: &[(&str, Value)]) {
    let changes: Map<String, Value> = changes
        .iter()
        .map(|(name, value)| ((*name).to_string(), value.clone()))
        .collect();
    let updated = panel::updated_settings(settings, key, &changes);
    settings_repo::update_setting(&ctx.app.db, settings.id, &[("ir_gateways", updated)]).await;
}

pub async fn render_edit(event: &CallbackEvent, text: String, buttons: InlineRows) -> anyhow::Result<()> {
    if event
        .edit(text.clone())
        .buttons(buttons.clone())
        .html()
        .await
        .is_ok()
    {
        return Ok(());
    }
    event.respond(text).buttons(buttons).html().await?;
    Ok(())
}
