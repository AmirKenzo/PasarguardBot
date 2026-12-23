use pgb_core::i18n::{is_text, tr};
use pgb_domain::pyfmt::{float_repr, py_strip};
use pgb_domain::repo::panels as panels_repo;
use pgb_services::Ctx;
use pgb_services::panels::bulk_increase::operation_texts;
use pgb_services::pyval::py_float_str;

use super::{keyboards, states, texts};
use crate::framework::{
    EditBuilder, EditTarget, EventCommon, HandlerResult, IntoMarkup, MessageEvent, MessageFilter, SendBuilder,
};
use crate::keyboards::admin::panel_back;
use crate::plugins::PluginContext;
use crate::shared::utils::pytext::state_value_text;
use crate::state;

fn parse_number(msg: &str) -> Option<f64> {
    py_float_str(msg).filter(|value| value.is_finite())
}

async fn state_text(ctx: &Ctx, user_id: i64, key: &str) -> Option<String> {
    state_value_text(&state::get_data(ctx, user_id, key).await)
}

async fn respond_with_optional_edit<M: IntoMarkup + Clone>(
    ctx: &Ctx,
    user_id: i64,
    last_msg_id: Option<String>,
    message_text: &str,
    buttons: M,
) -> HandlerResult {
    if let Some(message_id) = last_msg_id.and_then(|id| id.trim().parse::<i32>().ok()) {
        let edited = EditBuilder::new(
            ctx.tg.clone(),
            EditTarget {
                chat_id: user_id,
                message_id,
            },
            Some(message_text.to_string()),
        )
        .buttons(buttons.clone())
        .await;
        if edited.is_ok() {
            state::delete_data(ctx, user_id, states::STEP_KEY_LAST_MSG_ID).await;
            return Ok(());
        }
    }
    SendBuilder::new(ctx.tg.clone(), user_id, message_text)
        .buttons(buttons)
        .await?;
    Ok(())
}

async fn bulk_increase_message_handler(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let msg = event.text().to_string();
    if msg.is_empty() {
        return Ok(());
    }
    let ctx = event.ctx();
    let user_id = event.sender_id();

    if is_text("admin_menu.bulk_increase", &msg) {
        let panels = panels_repo::get_all_panels_reverse(&ctx.app.db).await?;
        if panels.is_empty() {
            SendBuilder::new(ctx.tg.clone(), user_id, tr("admin_bulk.no_panels", &[]))
                .buttons(panel_back())
                .await?;
            return Ok(());
        }
        SendBuilder::new(ctx.tg.clone(), user_id, tr("admin_bulk.select_panel", &[]))
            .buttons(keyboards::panel_selection_buttons(&panels))
            .await?;
        return Ok(());
    }

    let step = state::get_step(ctx, user_id).await;
    if step.as_deref() == Some(states::BULK_INCREASE_VOLUME_STEP) {
        let _ = event.delete().await;
        let last_msg_id = state_text(ctx, user_id, states::STEP_KEY_LAST_MSG_ID).await;
        let Some(volume) = parse_number(&msg) else {
            return respond_with_optional_edit(
                ctx,
                user_id,
                last_msg_id,
                &tr("admin_bulk.volume_invalid", &[]),
                panel_back(),
            )
            .await;
        };
        if volume == 0.0 {
            return respond_with_optional_edit(
                ctx,
                user_id,
                last_msg_id,
                &tr("admin_bulk.volume_zero", &[]),
                panel_back(),
            )
            .await;
        }
        let volume_str = float_repr(volume);
        state::set_data(ctx, user_id, states::STEP_KEY_VOLUME, volume_str.as_str()).await;
        state::set_step(ctx, user_id, states::PANEL_STEP).await;
        let panel_code = state_text(ctx, user_id, states::STEP_KEY_PANEL).await;
        let time_days = state_text(ctx, user_id, states::STEP_KEY_TIME).await;
        let (volume_text, time_text) = operation_texts(Some(&volume_str), time_days.as_deref());
        let message_text = texts::settings_menu_text(panel_code.as_deref(), &volume_text, &time_text);
        return respond_with_optional_edit(
            ctx,
            user_id,
            last_msg_id,
            &message_text,
            keyboards::settings_menu_buttons(),
        )
        .await;
    }

    if step.as_deref() == Some(states::BULK_INCREASE_TIME_STEP) {
        let _ = event.delete().await;
        let last_msg_id = state_text(ctx, user_id, states::STEP_KEY_LAST_MSG_ID).await;
        let Some(time_days) = texts::parse_day_amount(&msg) else {
            return respond_with_optional_edit(
                ctx,
                user_id,
                last_msg_id,
                &tr("admin_bulk.time_invalid", &[]),
                panel_back(),
            )
            .await;
        };
        if time_days == 0 {
            return respond_with_optional_edit(
                ctx,
                user_id,
                last_msg_id,
                &tr("admin_bulk.time_zero", &[]),
                panel_back(),
            )
            .await;
        }
        let time_str = time_days.to_string();
        state::set_data(ctx, user_id, states::STEP_KEY_TIME, time_str.as_str()).await;
        state::set_step(ctx, user_id, states::PANEL_STEP).await;
        let panel_code = state_text(ctx, user_id, states::STEP_KEY_PANEL).await;
        let volume = state_text(ctx, user_id, states::STEP_KEY_VOLUME).await;
        let (volume_text, time_text) = operation_texts(volume.as_deref(), Some(&time_str));
        let message_text = texts::settings_menu_text(panel_code.as_deref(), &volume_text, &time_text);
        return respond_with_optional_edit(
            ctx,
            user_id,
            last_msg_id,
            &message_text,
            keyboards::settings_menu_buttons(),
        )
        .await;
    }
    Ok(())
}

async fn bulk_increase_message_filter(event: MessageEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) || !event.is_private() {
        return false;
    }
    let msg = py_strip(event.text());
    if is_text("admin_menu.bulk_increase", msg) {
        return true;
    }
    let step = state::get_step(event.ctx(), event.sender_id())
        .await
        .unwrap_or_default();
    (step == states::BULK_INCREASE_VOLUME_STEP || step == states::BULK_INCREASE_TIME_STEP) && !msg.is_empty()
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .from_users(admins)
            .func(bulk_increase_message_filter),
        bulk_increase_message_handler,
    )?;
    Ok(())
}
