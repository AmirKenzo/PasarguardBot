use pgb_core::i18n::tr;
use pgb_domain::repo::settings as settings_repo;
use pgb_services::payments::ir_gateways::{Provider, panel};
use serde_json::Value;

use super::views::{
    KEY_DATA, MENU, PREFIX, SETTINGS_STEP, STEP_BONUS, STEP_MERCHANT, STEP_MIN, back_row, flag, list_buttons,
    menu_buttons, menu_text, render_edit, save,
};
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult, stop_propagation};
use crate::plugins::PluginContext;
use crate::state;

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(
        CallbackFilter::new().func_sync(|event| {
            if !event.bot().is_admin(event.sender_id()) {
                return false;
            }
            let data = event.data_str();
            data == MENU || data.starts_with(PREFIX)
        }),
        ir_gateways_admin_callback,
    )?;
    Ok(())
}

async fn ir_gateways_admin_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let data = event.data_str();
    let Some(settings) = settings_repo::get_settings(&ctx.app.db).await else {
        anyhow::bail!("settings row is missing");
    };
    if data == MENU {
        state::set_step(ctx, user_id, SETTINGS_STEP).await;
        render_edit(
            &event,
            tr("admin_ir_gateways.list", &[]),
            list_buttons(ctx, &settings),
        )
        .await?;
        return stop_propagation();
    }

    let rest = data.strip_prefix(PREFIX).unwrap_or(&data);
    let (key, action) = rest.split_once(':').unwrap_or((rest, ""));
    let Some(provider) = Provider::from_key(key) else {
        event
            .answer_alert(tr("admin_ir_gateways.unknown_gateway", &[]))
            .await?;
        return stop_propagation();
    };
    let values = panel::gateway_values(&settings, key);

    match action {
        "toggle" => {
            save(
                ctx,
                &settings,
                key,
                &[("enabled", Value::Bool(!flag(&values, "enabled")))],
            )
            .await;
        }
        "sandbox" => {
            let going_live = flag(&values, "sandbox");
            if going_live && !panel::is_valid_merchant(provider, &panel::stored_merchant(&settings, key)) {
                event
                    .answer_alert(tr(
                        "admin_ir_gateways.merchant_needed_for_live",
                        &[("title", &provider.title())],
                    ))
                    .await?;
                return stop_propagation();
            }
            save(ctx, &settings, key, &[("sandbox", Value::Bool(!going_live))]).await;
        }
        "bonus" => {
            save(
                ctx,
                &settings,
                key,
                &[("bonus_enabled", Value::Bool(!flag(&values, "bonus_enabled")))],
            )
            .await;
        }
        "test" => {
            let merchant = panel::stored_merchant(&settings, key);
            let sandbox = flag(&values, "sandbox");
            if !sandbox && merchant.trim().is_empty() {
                event
                    .answer_alert(tr(
                        "admin_ir_gateways.merchant_missing",
                        &[("title", &provider.title())],
                    ))
                    .await?;
                return stop_propagation();
            }
            let (ok, message) =
                panel::test_connection(&ctx.app.config.webapp_url, provider, &merchant, sandbox).await;
            let text: String = format!("{} {message}", if ok { "✅" } else { "❌" })
                .chars()
                .take(200)
                .collect();
            event.answer_alert(text).await?;
            return stop_propagation();
        }
        "merchant" | "limits" | "bonus_percent" => {
            let (step, prompt) = match action {
                "merchant" => (
                    STEP_MERCHANT,
                    tr(
                        "admin_ir_gateways.merchant_prompt",
                        &[
                            ("title", &provider.title()),
                            ("hint", &panel::merchant_hint(provider)),
                        ],
                    ),
                ),
                "limits" => (STEP_MIN, tr("admin_ir_gateways.min_amount_prompt", &[])),
                _ => (STEP_BONUS, tr("admin_ir_gateways.bonus_percent_prompt", &[])),
            };
            state::set_data(ctx, user_id, KEY_DATA, key).await;
            state::set_step(ctx, user_id, step).await;
            event.edit(prompt).buttons(back_row(key)).await?;
            return stop_propagation();
        }
        "" => {}
        _ => return stop_propagation(),
    }

    state::set_step(ctx, user_id, SETTINGS_STEP).await;
    let settings = settings_repo::get_settings(&ctx.app.db).await.unwrap_or(settings);
    render_edit(
        &event,
        menu_text(ctx, &settings, provider),
        menu_buttons(&settings, provider),
    )
    .await?;
    stop_propagation()
}
