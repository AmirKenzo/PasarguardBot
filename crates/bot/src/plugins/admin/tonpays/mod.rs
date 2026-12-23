use pgb_core::i18n::tr;
use pgb_domain::models::Settings;
use pgb_domain::pyfmt::{fmt_int_commas, py_strip};
use pgb_domain::repo::settings as settings_repo;
use pgb_services::Ctx;
use pgb_services::payments::gateway_admin::{tonpays_callback_url, tonpays_test_connection};
use pgb_services::payments::tonpays::{MODE_CUSTOM, MODE_STANDARD, api_key_for, gateway_mode};
use pgb_telegram::format::pystr::py_int_str;
use serde_json::Value;

use crate::framework::{
    CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation,
};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::plugins::PluginContext;
use crate::shared::utils::pytext::is_decimal;
use crate::state;

const MENU: &str = "tonpays_admin";
const PREFIX: &str = "tonpays_admin:";

const STEP_KEY: &str = "tonpays_set_key";
const STEP_CUSTOM_KEY: &str = "tonpays_set_custom_key";
const STEP_MIN: &str = "tonpays_set_min";
const STEP_MAX: &str = "tonpays_set_max";
const STEP_BONUS: &str = "tonpays_set_bonus";
const STEPS: [&str; 5] = [STEP_KEY, STEP_CUSTOM_KEY, STEP_MIN, STEP_MAX, STEP_BONUS];

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_callback(
        CallbackFilter::new().func_sync(move |event| {
            if !admins.contains(&event.sender_id()) {
                return false;
            }
            let data = event.data_str();
            data == MENU || data.starts_with(PREFIX)
        }),
        tonpays_admin_callback,
    )?;
    kenzo.on_message(
        MessageFilter::new().incoming().func(message_filter),
        tonpays_admin_message,
    )?;
    Ok(())
}

fn mask_key(key: Option<String>) -> String {
    let key = key.unwrap_or_default();
    let key = py_strip(&key);
    if key.is_empty() {
        return tr("admin_tonpays.key_not_set", &[]);
    }
    let chars: Vec<char> = key.chars().collect();
    if chars.len() > 10 {
        let head: String = chars[..4].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}****{tail}")
    } else {
        "****".to_string()
    }
}

fn int_setting(settings: &Settings, key: &str) -> i64 {
    settings.get_i64(key).unwrap_or(0)
}

fn menu_text(ctx: &Ctx, settings: &Settings) -> String {
    let mode = gateway_mode(settings);
    let hook = tonpays_callback_url(&ctx.app.config.webapp_url);
    let status = if settings.flag("tonpays_enabled") {
        tr("admin_tonpays.status_active", &[])
    } else {
        tr("admin_tonpays.status_inactive", &[])
    };
    let mode_text = if mode == MODE_CUSTOM {
        tr("admin_tonpays.mode_custom", &[])
    } else {
        tr("admin_tonpays.mode_classic", &[])
    };
    let bonus_flag = if settings.flag("tonpays_bonus_enabled") {
        "✅"
    } else {
        "❌"
    };
    let hook_text = match hook {
        Some(hook) => format!("<code>{hook}</code>"),
        None => tr("admin_tonpays.webhook_url_missing", &[]),
    };
    tr(
        "admin_tonpays.menu",
        &[
            ("status", &status),
            ("mode", &mode_text),
            ("classic_key", &mask_key(settings.get_str("tonpays_api_key"))),
            ("custom_key", &mask_key(settings.get_str("tonpays_custom_key"))),
            (
                "min_amount",
                &fmt_int_commas(int_setting(settings, "tonpays_deposit_min")),
            ),
            (
                "max_amount",
                &fmt_int_commas(int_setting(settings, "tonpays_deposit_max")),
            ),
            ("bonus_percent", &int_setting(settings, "tonpays_bonus_percent")),
            ("bonus_mark", &bonus_flag),
            ("webhook", &hook_text),
        ],
    )
}

fn menu_buttons(settings: &Settings) -> InlineRows {
    let mode = gateway_mode(settings);
    let toggle = if settings.flag("tonpays_enabled") {
        tr("admin_tonpays.turn_off_button", &[])
    } else {
        tr("admin_tonpays.turn_on_button", &[])
    };
    let mode_label = if mode == MODE_CUSTOM {
        tr("admin_tonpays.mode_button_custom", &[])
    } else {
        tr("admin_tonpays.mode_button_classic", &[])
    };
    let bonus_flag = if settings.flag("tonpays_bonus_enabled") {
        "✅"
    } else {
        "❌"
    };
    vec![
        vec![InlineButton::inline(toggle, format!("{PREFIX}toggle"))],
        vec![InlineButton::inline(
            tr("admin_tonpays.mode_button", &[("mode", &mode_label)]),
            format!("{PREFIX}mode"),
        )],
        vec![
            InlineButton::inline(
                tr("admin_tonpays.classic_key_button", &[]),
                format!("{PREFIX}key"),
            ),
            InlineButton::inline(
                tr("admin_tonpays.custom_key_button", &[]),
                format!("{PREFIX}custom_key"),
            ),
        ],
        vec![InlineButton::inline(
            tr("admin_tonpays.test_connection_button", &[]),
            format!("{PREFIX}test"),
        )],
        vec![InlineButton::inline(
            tr("admin_tonpays.limits_button", &[]),
            format!("{PREFIX}limits"),
        )],
        vec![
            InlineButton::inline(
                tr("admin_tonpays.bonus_button", &[("mark", &bonus_flag)]),
                format!("{PREFIX}bonus"),
            ),
            InlineButton::inline(
                tr("admin_tonpays.bonus_percent_button", &[]),
                format!("{PREFIX}bonus_percent"),
            ),
        ],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            "BackTOSettingsCardToCard",
        )],
    ]
}

fn back_row() -> InlineRows {
    vec![vec![InlineButton::inline(tr("common.back", &[]), MENU)]]
}

async fn load_settings(ctx: &Ctx) -> anyhow::Result<std::sync::Arc<Settings>> {
    settings_repo::get_settings(&ctx.app.db)
        .await
        .ok_or_else(|| anyhow::anyhow!("'NoneType' object has no attribute 'id'"))
}

async fn update(ctx: &Ctx, settings: &Settings, updates: &[(&str, Value)]) {
    settings_repo::update_setting(&ctx.app.db, settings.id, updates).await;
}

async fn tonpays_admin_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let data = event.data_str();
    let action = if data == MENU {
        ""
    } else {
        data.strip_prefix(PREFIX).unwrap_or(&data)
    };
    let settings = load_settings(ctx).await?;

    match action {
        "toggle" => {
            let enabled = settings.flag("tonpays_enabled");
            update(ctx, &settings, &[("tonpays_enabled", Value::Bool(!enabled))]).await;
            if !enabled {
                event
                    .answer_alert(tr("admin_tonpays.disclaimer_alert", &[]))
                    .await?;
            }
        }
        "mode" => {
            let new_mode = if gateway_mode(&settings) == MODE_CUSTOM {
                MODE_STANDARD
            } else {
                MODE_CUSTOM
            };
            update(ctx, &settings, &[("tonpays_mode", Value::from(new_mode))]).await;
        }
        "bonus" => {
            let enabled = settings.flag("tonpays_bonus_enabled");
            update(
                ctx,
                &settings,
                &[("tonpays_bonus_enabled", Value::Bool(!enabled))],
            )
            .await;
        }
        "test" => {
            let mode = gateway_mode(&settings);
            let key = api_key_for(&settings, mode);
            if key.is_empty() {
                event
                    .answer_alert(tr("admin_tonpays.selected_key_missing", &[]))
                    .await?;
                return stop_propagation();
            }
            let (ok, message) = tonpays_test_connection(&key, mode).await;
            let mark = if ok { "✅" } else { "❌" };
            event.answer_alert(format!("{mark} {message}")).await?;
            return stop_propagation();
        }
        "key" | "custom_key" | "limits" | "bonus_percent" => {
            let (step, prompt) = match action {
                "key" => (STEP_KEY, tr("admin_tonpays.classic_key_prompt", &[])),
                "custom_key" => (STEP_CUSTOM_KEY, tr("admin_tonpays.custom_key_prompt", &[])),
                "limits" => (STEP_MIN, tr("admin_tonpays.min_amount_prompt", &[])),
                _ => (STEP_BONUS, tr("admin_tonpays.bonus_percent_prompt", &[])),
            };
            state::set_step(ctx, event.sender_id(), step).await;
            event.edit(prompt).buttons(back_row()).await?;
            return stop_propagation();
        }
        _ => {}
    }

    if data == MENU {
        state::set_step(ctx, event.sender_id(), "SettingsCardToCard").await;
    }
    let settings = load_settings(ctx).await?;
    let text = menu_text(ctx, &settings);
    let buttons = menu_buttons(&settings);
    if event
        .edit(text.clone())
        .buttons(buttons.clone())
        .html()
        .await
        .is_err()
    {
        event.respond(text).buttons(buttons).html().await?;
    }
    stop_propagation()
}

async fn message_filter(event: MessageEvent) -> bool {
    let ctx = event.ctx();
    if !ctx.app.config.admin_ids.contains(&event.sender_id()) || !event.is_private() {
        return false;
    }
    state::get_step(ctx, event.sender_id())
        .await
        .is_some_and(|step| STEPS.contains(&step.as_str()))
}

fn value_int(value: &Value) -> anyhow::Result<i64> {
    match value {
        Value::Null => Ok(0),
        Value::Number(number) => number
            .as_i64()
            .ok_or_else(|| anyhow::anyhow!("invalid stored number")),
        Value::String(text) if text.is_empty() => Ok(0),
        Value::String(text) => py_int_str(text)
            .ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: {text:?}")),
        Value::Bool(flag) => Ok(i64::from(*flag)),
        other => anyhow::bail!("int() argument must be a string or a number, not {other}"),
    }
}

async fn tonpays_admin_message(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let step = state::get_step(ctx, user_id).await.unwrap_or_default();
    let text = py_strip(event.raw_text()).to_string();
    let settings = load_settings(ctx).await?;

    if step == STEP_KEY || step == STEP_CUSTOM_KEY {
        if text.is_empty() || text.chars().count() > 256 || text.contains(' ') {
            event
                .respond(tr("admin_tonpays.key_invalid", &[]))
                .buttons(back_row())
                .await?;
            return stop_propagation();
        }
        let field = if step == STEP_KEY {
            "tonpays_api_key"
        } else {
            "tonpays_custom_key"
        };
        update(ctx, &settings, &[(field, Value::from(text.as_str()))]).await;
        let mode = if step == STEP_KEY {
            MODE_STANDARD
        } else {
            MODE_CUSTOM
        };
        let (ok, message) = tonpays_test_connection(&text, mode).await;
        let mark = if ok { "🟢" } else { "🔴" };
        event
            .respond(tr(
                "admin_tonpays.key_saved",
                &[("mark", &mark), ("message", &message)],
            ))
            .await?;
    } else if step == STEP_MIN || step == STEP_MAX || step == STEP_BONUS {
        let value = text.replace(',', "");
        if !is_decimal(&value) {
            event
                .respond(tr("admin_tonpays.not_a_number", &[]))
                .buttons(back_row())
                .await?;
            return stop_propagation();
        }
        let number = py_int_str(&value)
            .ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: {value:?}"))?;
        if step == STEP_MIN {
            state::set_data(ctx, user_id, "tonpays_min", number).await;
            state::set_step(ctx, user_id, STEP_MAX).await;
            event
                .respond(tr("admin_tonpays.max_amount_prompt", &[]))
                .buttons(back_row())
                .await?;
            return stop_propagation();
        }
        if step == STEP_MAX {
            let min_value = value_int(&state::get_data(ctx, user_id, "tonpays_min").await)?;
            if number < min_value {
                event
                    .respond(tr("admin_tonpays.max_below_min", &[]))
                    .buttons(back_row())
                    .await?;
                return stop_propagation();
            }
            update(
                ctx,
                &settings,
                &[
                    ("tonpays_deposit_min", Value::from(min_value)),
                    ("tonpays_deposit_max", Value::from(number)),
                ],
            )
            .await;
            event.respond(tr("admin_tonpays.limits_saved", &[])).await?;
        } else {
            if number > 100 {
                event
                    .respond(tr("admin_tonpays.bonus_percent_out_of_range", &[]))
                    .buttons(back_row())
                    .await?;
                return stop_propagation();
            }
            update(ctx, &settings, &[("tonpays_bonus_percent", Value::from(number))]).await;
            event
                .respond(tr("admin_tonpays.bonus_percent_saved", &[]))
                .await?;
        }
    }

    state::clear_user(ctx, user_id).await;
    state::set_step(ctx, user_id, "SettingsCardToCard").await;
    let settings = load_settings(ctx).await?;
    event
        .respond(menu_text(ctx, &settings))
        .buttons(menu_buttons(&settings))
        .html()
        .await?;
    stop_propagation()
}
