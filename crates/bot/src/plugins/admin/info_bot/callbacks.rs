use grammers_tl_types as tl;
use pgb_core::i18n::tr;
use pgb_services::Ctx;
use pgb_telegram::TgError;

use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult};
use crate::keyboards::markup::InlineRows;
use crate::plugins::PluginContext;
use crate::plugins::user::services::rich::edit_rich_message;

use super::service;
use super::states::{STATS_PREFIX, is_period};
use super::{keyboards, top_customers};

async fn show(
    ctx: &Ctx,
    event: &CallbackEvent,
    section: &str,
    blocks: anyhow::Result<Vec<tl::enums::PageBlock>>,
    fallback_text: impl AsyncFnOnce() -> anyhow::Result<String>,
    fallback_buttons: InlineRows,
) -> anyhow::Result<()> {
    let rich = match blocks {
        Ok(blocks) => edit_rich_message(ctx, event, blocks, None).await,
        Err(err) => Err(err),
    };
    if let Err(rich_exc) = rich {
        tracing::warn!("stats:{section} rich edit failed, falling back: {rich_exc}");
        let text = fallback_text().await?;
        event.edit(text).buttons(fallback_buttons).await?;
    }
    Ok(())
}

fn period_parts(action: &str) -> (String, bool) {
    let parts: Vec<&str> = action.split(':').collect();
    let mut period = parts.get(1).copied().unwrap_or("1d").to_string();
    if !is_period(&period) {
        period = "1d".into();
    }
    let force = parts.get(2) == Some(&"refresh");
    (period, force)
}

async fn run(ctx: &Ctx, event: &CallbackEvent, action: &str) -> anyhow::Result<()> {
    event.answer().await?;

    if action == "main" || action == "refresh" {
        let payload = service::main_payload(ctx, action == "refresh").await?;
        let blocks = Ok(service::main_rich_blocks(&payload));
        return show(
            ctx,
            event,
            "main",
            blocks,
            async || Ok(service::main_text(&payload)),
            keyboards::main_menu_buttons(),
        )
        .await;
    }

    if action == "revenue" || action.starts_with("revenue:") {
        let (period, force) = period_parts(action);
        let payload = service::revenue_payload(ctx, &period, force).await?;
        let blocks = Ok(service::revenue_rich_blocks(&payload));
        return show(
            ctx,
            event,
            "revenue",
            blocks,
            async || Ok(service::revenue_text(&payload)),
            keyboards::period_buttons("revenue", &period),
        )
        .await;
    }

    if let Some(view) = action.strip_prefix("top:") {
        let view = if ["today", "spend", "recharge", "config"].contains(&view) {
            view
        } else {
            "today"
        };
        let blocks = top_customers::top_customers_rich_blocks(ctx, view).await;
        return show(
            ctx,
            event,
            "top",
            blocks,
            async || top_customers::build_top_customers_message(ctx, view).await,
            keyboards::top_buttons(view),
        )
        .await;
    }

    if action == "services" || action.starts_with("services:") {
        let (period, force) = period_parts(action);
        let payload = service::services_payload(ctx, &period, force).await?;
        let blocks = Ok(service::services_rich_blocks(&payload));
        return show(
            ctx,
            event,
            "services",
            blocks,
            async || Ok(service::services_text(&payload)),
            keyboards::period_buttons("services", &period),
        )
        .await;
    }

    if action == "system" || action == "system:refresh" {
        let ping_sec = service::measure_ping(ctx).await?;
        let payload = service::system_payload(ctx, action == "system:refresh").await?;
        let blocks = Ok(service::system_rich_blocks(ctx, &payload, ping_sec));
        return show(
            ctx,
            event,
            "system",
            blocks,
            async || Ok(service::system_text(ctx, &payload, ping_sec)),
            keyboards::system_buttons(),
        )
        .await;
    }

    Ok(())
}

fn is_not_modified(err: &anyhow::Error) -> bool {
    err.downcast_ref::<TgError>()
        .is_some_and(|err| err.rpc_name() == Some("MESSAGE_NOT_MODIFIED"))
}

async fn stats_panel_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let data = event.data_str();
    let data = data.trim();
    let action = data.strip_prefix(STATS_PREFIX).unwrap_or(data).to_string();
    if let Err(exc) = run(&ctx, &event, &action).await
        && !is_not_modified(&exc)
    {
        tracing::error!("Stats panel error [{action}]: {exc}");
        let _ = event.answer_alert(tr("admin_stats.load_failed", &[])).await;
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(
        CallbackFilter::new()
            .pattern(r"^stats:")
            .func_sync(|event: &CallbackEvent| event.bot().is_admin(event.sender_id())),
        stats_panel_callback,
    )?;
    Ok(())
}
