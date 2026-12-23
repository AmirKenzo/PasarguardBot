use pgb_core::i18n::tr;
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::settings as settings_repo;
use pgb_services::payments::ir_gateways::{Provider, panel};
use pgb_services::payments::support::{py_int, py_str, truthy};
use serde_json::Value;

use super::views::{
    KEY_DATA, MIN_DATA, MIN_DEPOSIT, SETTINGS_STEP, STEP_MAX, STEP_MERCHANT, STEP_MIN, STEPS, back_row,
    menu_buttons, menu_text, save,
};
use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation};
use crate::plugins::PluginContext;
use crate::shared::utils::pytext::decimal_to_i64;
use crate::state;

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_message(
        MessageFilter::new().incoming().func(message_filter),
        ir_gateways_admin_message,
    )?;
    Ok(())
}

async fn message_filter(event: MessageEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) || !event.is_private() {
        return false;
    }
    state::get_step(event.ctx(), event.sender_id())
        .await
        .is_some_and(|step| STEPS.contains(&step.as_str()))
}

async fn ir_gateways_admin_message(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let step = state::get_step(ctx, user_id).await.unwrap_or_default();
    let stored_key = state::get_data(ctx, user_id, KEY_DATA).await;
    let provider = match &stored_key {
        Value::Null => None,
        value => Provider::from_key(&py_str(value)),
    };
    let Some(provider) = provider else {
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, SETTINGS_STEP).await;
        return stop_propagation();
    };
    let key = provider.key();
    let text = py_strip(event.raw_text()).to_string();
    let Some(settings) = settings_repo::get_settings(&ctx.app.db).await else {
        anyhow::bail!("settings row is missing");
    };

    if step == STEP_MERCHANT {
        if !panel::is_valid_merchant(provider, &text) {
            event
                .respond(tr(
                    "admin_ir_gateways.merchant_invalid",
                    &[("hint", &panel::merchant_hint(provider))],
                ))
                .buttons(back_row(key))
                .await?;
            return stop_propagation();
        }
        save(ctx, &settings, key, &[("merchant", Value::from(text.as_str()))]).await;
        let (ok, message) = panel::test_connection(&ctx.app.config.webapp_url, provider, &text, false).await;
        event
            .respond(tr(
                "admin_ir_gateways.merchant_saved",
                &[("mark", &(if ok { "🟢" } else { "🔴" })), ("message", &message)],
            ))
            .await?;
    } else {
        let value = text.replace(',', "");
        let Some(number) = decimal_to_i64(&value) else {
            event
                .respond(tr("admin_ir_gateways.not_a_number", &[]))
                .buttons(back_row(key))
                .await?;
            return stop_propagation();
        };
        if step == STEP_MIN {
            if number < MIN_DEPOSIT {
                event
                    .respond(tr("admin_ir_gateways.min_amount_too_low", &[]))
                    .buttons(back_row(key))
                    .await?;
                return stop_propagation();
            }
            state::set_data(ctx, user_id, MIN_DATA, number).await;
            state::set_step(ctx, user_id, STEP_MAX).await;
            event
                .respond(tr("admin_ir_gateways.max_amount_prompt", &[]))
                .buttons(back_row(key))
                .await?;
            return stop_propagation();
        }
        if step == STEP_MAX {
            let stored_min = state::get_data(ctx, user_id, MIN_DATA).await;
            let min_value = if truthy(&stored_min) {
                py_int(&stored_min).ok_or_else(|| anyhow::anyhow!("invalid stored minimum"))?
            } else {
                0
            };
            if number < min_value {
                event
                    .respond(tr("admin_ir_gateways.max_below_min", &[]))
                    .buttons(back_row(key))
                    .await?;
                return stop_propagation();
            }
            save(
                ctx,
                &settings,
                key,
                &[
                    ("deposit_min", Value::from(min_value)),
                    ("deposit_max", Value::from(number)),
                ],
            )
            .await;
            event.respond(tr("admin_ir_gateways.limits_saved", &[])).await?;
        } else {
            if number > 100 {
                event
                    .respond(tr("admin_ir_gateways.bonus_percent_out_of_range", &[]))
                    .buttons(back_row(key))
                    .await?;
                return stop_propagation();
            }
            save(ctx, &settings, key, &[("bonus_percent", Value::from(number))]).await;
            event
                .respond(tr("admin_ir_gateways.bonus_percent_saved", &[]))
                .await?;
        }
    }

    state::clear_user(ctx, user_id).await;
    state::set_step(ctx, user_id, SETTINGS_STEP).await;
    let settings = settings_repo::get_settings(&ctx.app.db).await.unwrap_or(settings);
    event
        .respond(menu_text(ctx, &settings, provider))
        .buttons(menu_buttons(&settings, provider))
        .html()
        .await?;
    stop_propagation()
}
