use pgb_core::i18n::tr;
use std::sync::Arc;

use pgb_domain::models::Panels;
use pgb_services::Ctx;
use pgb_services::panels::bulk_increase::{
    BulkState, ProgressCallback, get_panel_strategies, load_panel_jobs, operation_texts, resolve_bulk_panels,
    run_bulk_increase_with_progress,
};

use super::{keyboards, states, texts};
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult};
use crate::keyboards::admin::panel_admin_buttons;
use crate::plugins::PluginContext;
use crate::shared::utils::pytext::state_value_text;
use crate::state;

async fn state_text(ctx: &Ctx, user_id: i64, key: &str) -> Option<String> {
    state_value_text(&state::get_data(ctx, user_id, key).await)
}

pub async fn clear_bulk_increase_steps(ctx: &Ctx, admin_id: i64) {
    for key in states::STEP_KEYS {
        state::delete_data(ctx, admin_id, key).await;
    }
    state::set_step(ctx, admin_id, states::PANEL_STEP).await;
}

async fn run_from_bot(
    event: &CallbackEvent,
    panels: &[Panels],
    volume: Option<&str>,
    time_days: Option<&str>,
    panel_text: &str,
) -> HandlerResult {
    let progress_event = event.clone();
    let on_progress: ProgressCallback = Arc::new(move |state: BulkState, issues: Vec<String>| {
        let event = progress_event.clone();
        Box::pin(async move {
            if let Err(err) = event.edit(texts::build_progress_message(&state, &issues)).await {
                tracing::debug!("Bulk increase progress edit skipped: {err}");
            }
        })
    });
    let ctx = event.ctx();
    let (state, issues) = run_bulk_increase_with_progress(
        ctx,
        panels,
        volume,
        time_days,
        panel_text,
        Some(event.sender_id()),
        Some(on_progress),
    )
    .await?;
    clear_bulk_increase_steps(ctx, event.sender_id()).await;
    if let Err(err) = event
        .edit(texts::build_result_message(&state, &issues))
        .buttons(panel_admin_buttons(&ctx.app.config.webapp_url))
        .await
    {
        tracing::debug!("Bulk increase progress edit skipped: {err}");
    }
    Ok(())
}

fn bulk_increase_callback_filter(event: &CallbackEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) || event.data().is_empty() {
        return false;
    }
    let data = event.data_str();
    data.starts_with(states::BULK_INCREASE_PANEL_PREFIX) || data.starts_with("bulk_increase_")
}

async fn load_settings(ctx: &Ctx, user_id: i64) -> (Option<String>, Option<String>, Option<String>) {
    (
        state_text(ctx, user_id, states::STEP_KEY_PANEL).await,
        state_text(ctx, user_id, states::STEP_KEY_VOLUME).await,
        state_text(ctx, user_id, states::STEP_KEY_TIME).await,
    )
}

async fn panels_or_error(
    event: &CallbackEvent,
    panel_code: Option<&str>,
) -> anyhow::Result<Option<Vec<Panels>>> {
    let ctx = event.ctx();
    let panels = resolve_bulk_panels(ctx, panel_code.unwrap_or_default()).await?;
    if panels.is_empty() {
        event
            .edit(tr("admin_bulk.no_panels", &[]))
            .buttons(panel_admin_buttons(&ctx.app.config.webapp_url))
            .await?;
        return Ok(None);
    }
    Ok(Some(panels))
}

async fn bulk_increase_callback_handler(event: CallbackEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let data = event.data_str();

    if data.starts_with(states::BULK_INCREASE_PANEL_PREFIX) {
        let panel_code = data.split(':').nth(1).unwrap_or_default().to_string();
        state::set_data(ctx, user_id, states::STEP_KEY_PANEL, panel_code.as_str()).await;
        event
            .edit(texts::initial_settings_menu_text(Some(&panel_code)))
            .buttons(keyboards::settings_menu_buttons())
            .await?;
    } else if data == states::BULK_INCREASE_SET_VOLUME || data == states::BULK_INCREASE_SET_TIME {
        let volume = data == states::BULK_INCREASE_SET_VOLUME;
        let (kind, step, prompt) = if volume {
            (
                "volume",
                states::BULK_INCREASE_VOLUME_STEP,
                tr("admin_bulk.volume_prompt", &[]),
            )
        } else {
            (
                "time",
                states::BULK_INCREASE_TIME_STEP,
                tr("admin_bulk.time_prompt", &[]),
            )
        };
        state::set_data(ctx, user_id, states::STEP_KEY_STEP, kind).await;
        state::set_step(ctx, user_id, step).await;
        event
            .edit(prompt)
            .buttons(keyboards::volume_input_back_button())
            .await?;
        state::set_data(
            ctx,
            user_id,
            states::STEP_KEY_LAST_MSG_ID,
            event.message_id().to_string(),
        )
        .await;
    } else if data == states::BULK_INCREASE_BACK {
        let (panel_code, volume, time_days) = load_settings(ctx, user_id).await;
        let (volume_text, time_text) = operation_texts(volume.as_deref(), time_days.as_deref());
        event
            .edit(texts::settings_menu_text(
                panel_code.as_deref(),
                &volume_text,
                &time_text,
            ))
            .buttons(keyboards::settings_menu_buttons())
            .await?;
    } else if data == states::BULK_INCREASE_CANCEL {
        clear_bulk_increase_steps(ctx, user_id).await;
        event
            .edit(tr("admin_bulk.cancelled", &[]))
            .buttons(panel_admin_buttons(&ctx.app.config.webapp_url))
            .await?;
    } else if data == states::BULK_INCREASE_CONFIRM {
        let (panel_code, volume, time_days) = load_settings(ctx, user_id).await;
        if volume.is_none() && time_days.is_none() {
            event.answer_alert(tr("admin_bulk.nothing_set", &[])).await?;
            return Ok(());
        }
        let Some(panels) = panels_or_error(&event, panel_code.as_deref()).await? else {
            return Ok(());
        };
        let panel_text = texts::panel_scope_text(panel_code.as_deref(), panels.len());
        let (volume_text, time_text) = operation_texts(volume.as_deref(), time_days.as_deref());
        event
            .edit(texts::preflight_checking_text(
                &panel_text,
                &volume_text,
                &time_text,
            ))
            .await?;
        let jobs = load_panel_jobs(ctx, &panels).await;
        let strategies = get_panel_strategies(&panels).await;
        let preflight_message = texts::build_preflight_message(
            &panels,
            &jobs,
            &strategies,
            &volume_text,
            &time_text,
            &panel_text,
        );
        let target_services = texts::target_services(&jobs, &strategies);
        let builder = event.edit(preflight_message);
        if target_services > 0 {
            builder.buttons(keyboards::preflight_buttons()).await?;
        } else {
            builder
                .buttons(panel_admin_buttons(&ctx.app.config.webapp_url))
                .await?;
        }
    } else if data == states::BULK_INCREASE_APPLY {
        let (panel_code, volume, time_days) = load_settings(ctx, user_id).await;
        if volume.is_none() && time_days.is_none() {
            event.answer_alert(tr("admin_bulk.nothing_set", &[])).await?;
            return Ok(());
        }
        let Some(panels) = panels_or_error(&event, panel_code.as_deref()).await? else {
            return Ok(());
        };
        let panel_text = texts::panel_scope_text(panel_code.as_deref(), panels.len());
        run_from_bot(
            &event,
            &panels,
            volume.as_deref(),
            time_days.as_deref(),
            &panel_text,
        )
        .await?;
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(
        CallbackFilter::new().func_sync(bulk_increase_callback_filter),
        bulk_increase_callback_handler,
    )?;
    Ok(())
}
