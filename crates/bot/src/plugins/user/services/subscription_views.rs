use crate::keyboards::registry::static_text;
use chrono::Utc;
use grammers_tl_types as tl;
use pgb_core::i18n::tr;
use pgb_domain::models::Service;
use pgb_services::Ctx;
use pgb_services::billing::panel_tools::{fetch_menu_config_links, require_panel_userid};
use pgb_services::webapp::config_links::{config_link_display_name, telegram_proxy_open_url};

use super::helpers::{SUB_LINKS_PAGE_LIMIT, alert, back_to_service, find_panel, find_service, is_owner};
use super::rich::{details, divider, edit_rich_message, paragraph, rt, rt_bold, rt_concat, table};
use pgb_services::webapp::usage_chart::fetch_day_node_usage;

use crate::framework::{CallbackEvent, EventCommon, HandlerResult};
use crate::keyboards::buy::{
    ms_sub_links_back_button, ms_sub_links_get_all_button, ms_sub_links_next_button, ms_sub_links_prev_button,
};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::shared::utils::usage_chart::{
    build_day_detail_buttons, build_day_detail_message, build_usage_chart_buttons, build_usage_chart_message,
    fetch_daily_usage,
};

pub(crate) fn en_ago(ts: Option<i64>, now: i64) -> String {
    let Some(ts) = ts else {
        return "unknown".to_string();
    };
    let sec = (now - ts).max(0);
    if sec < 60 {
        "just now".to_string()
    } else if sec < 3600 {
        format!("{}m ago", sec / 60)
    } else if sec < 86_400 {
        format!("{}h ago", sec / 3600)
    } else if sec < 2_592_000 {
        format!("{}d ago", sec / 86_400)
    } else if sec < 31_536_000 {
        format!("{}mo ago", sec / 2_592_000)
    } else {
        format!("{}y ago", sec / 31_536_000)
    }
}

async fn resolve_service(
    ctx: &Ctx,
    event: &CallbackEvent,
    code: &str,
) -> anyhow::Result<Option<(Service, i64)>> {
    let Some(service) = find_service(ctx, code.parse().unwrap_or(-1)).await else {
        alert(event, static_text("services.not_found")).await?;
        return Ok(None);
    };
    let panel_code = service.in_panel.unwrap_or_default();
    Ok(Some((service, panel_code)))
}

pub async fn display_subscription_links(
    ctx: &Ctx,
    event: &CallbackEvent,
    service_code: &str,
    current_page: i64,
    selected_index: Option<usize>,
) -> HandlerResult {
    let outcome = render_subscription_links(ctx, event, service_code, current_page, selected_index).await;
    if let Err(err) = outcome {
        tracing::error!("subscription links failed code={service_code}: {err:#}");
        event.edit(static_text("services.links_failed")).send().await?;
    }
    Ok(())
}

async fn render_subscription_links(
    ctx: &Ctx,
    event: &CallbackEvent,
    service_code: &str,
    current_page: i64,
    selected_index: Option<usize>,
) -> anyhow::Result<()> {
    let Some((service, panel_code)) = resolve_service(ctx, event, service_code).await? else {
        return Ok(());
    };
    if super::helpers::deny_unless_owner_or_admin(event, &service).await? {
        return Ok(());
    }
    let Some(info_panel) = find_panel(ctx, panel_code).await else {
        alert(event, static_text("shop.panel_not_found")).await?;
        return Ok(());
    };

    let links = fetch_menu_config_links(&info_panel, require_panel_userid(&service).ok()).await;
    if links.is_empty() {
        event.edit(static_text("services.no_links")).send().await?;
        return Ok(());
    }

    let total_links = links.len();
    let num_pages = total_links.div_ceil(SUB_LINKS_PAGE_LIMIT).max(1) as i64;
    let page = current_page.clamp(1, num_pages);
    let start_index = (page as usize - 1) * SUB_LINKS_PAGE_LIMIT;
    let end_index = (start_index + SUB_LINKS_PAGE_LIMIT).min(total_links);
    let current_links = &links[start_index..end_index];

    let mut navigation: Vec<InlineButton> = Vec::new();
    if page > 1 {
        navigation.push(ms_sub_links_prev_button(ctx, service_code, page).await);
    }
    if page < num_pages {
        navigation.push(ms_sub_links_next_button(ctx, service_code, page).await);
    }
    let back_links = back_to_service(ctx, event.sender_id(), service_code).await;

    let mut link_buttons: InlineRows = Vec::new();
    let mut row: Vec<InlineButton> = Vec::new();
    for (offset, link) in current_links.iter().enumerate() {
        let position = start_index + offset;
        let name = config_link_display_name(link, position);
        row.push(match telegram_proxy_open_url(link) {
            Some(proxy_url) => InlineButton::url(name, proxy_url),
            None => InlineButton::inline(name, format!("showSubLink:{service_code}:{position}")),
        });
        if row.len() == 2 {
            link_buttons.push(std::mem::take(&mut row));
        }
    }
    if !row.is_empty() {
        link_buttons.push(row);
    }
    if !navigation.is_empty() {
        link_buttons.push(navigation);
    }
    link_buttons.push(vec![ms_sub_links_get_all_button(ctx, service_code).await]);
    link_buttons.push(vec![ms_sub_links_back_button(ctx, &back_links).await]);
    let mut message = String::new();
    if let Some(index) = selected_index.filter(|index| *index < links.len()) {
        let name = config_link_display_name(&links[index], index);
        message = format!("**{name}**\n`{}`\n\n", links[index]);
    }
    message.push_str(static_text("services.pick_config"));
    event.edit(message).buttons(link_buttons).send().await?;
    Ok(())
}

pub async fn display_subscription_clients(
    ctx: &Ctx,
    event: &CallbackEvent,
    service_code: &str,
) -> HandlerResult {
    let back = back_to_service(ctx, event.sender_id(), service_code).await;
    let buttons: InlineRows = vec![vec![InlineButton::inline(static_text("common.back_plain"), back)]];
    if let Err(err) = render_subscription_clients(ctx, event, service_code, &buttons).await {
        tracing::error!("subscription clients failed code={service_code}: {err:#}");
        event
            .edit(static_text("services.clients_failed"))
            .buttons(buttons)
            .send()
            .await?;
    }
    Ok(())
}

async fn render_subscription_clients(
    ctx: &Ctx,
    event: &CallbackEvent,
    service_code: &str,
    buttons: &InlineRows,
) -> anyhow::Result<()> {
    let Some((service, panel_code)) = resolve_service(ctx, event, service_code).await? else {
        return Ok(());
    };
    let Some(info_panel) = find_panel(ctx, panel_code).await else {
        alert(event, static_text("shop.panel_not_found")).await?;
        return Ok(());
    };
    let client = pgb_services::billing::panel_tools::panel_client(&info_panel);
    let result = client
        .get_user_sub_update_list_by_username(&service.username, &pgb_panel::client::PageParams::default())
        .await?;
    let updates = result.updates.unwrap_or_default();
    if updates.is_empty() {
        event
            .edit(static_text("services.no_clients"))
            .buttons(buttons.clone())
            .send()
            .await?;
        return Ok(());
    }

    let mut rows: Vec<(i64, String, String)> = updates
        .iter()
        .map(|item| {
            (
                item.created_at.timestamp(),
                item.user_agent.clone(),
                String::new(),
            )
        })
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.0));
    let now = Utc::now().timestamp();
    let total = rows.len();
    let visible: Vec<(i64, String)> = rows
        .iter()
        .take(10)
        .map(|(ts, agent, _)| (*ts, agent.clone()))
        .collect();
    let newest = rows.first().map(|row| row.0);
    let oldest = rows.last().map(|row| row.0);

    let info_rows: Vec<(String, String)> = vec![
        (tr("services.updates_config", &[]), service.username.clone()),
        (tr("services.updates_code", &[]), service.code.to_string()),
        (tr("services.updates_count", &[]), total.to_string()),
        (
            tr("services.updates_shown", &[]),
            tr("services.updates_latest", &[("count", &visible.len())]),
        ),
        (tr("services.updates_last", &[]), en_ago(newest, now)),
        (tr("services.updates_first", &[]), en_ago(oldest, now)),
    ];
    let hidden = total.saturating_sub(visible.len());

    let mut blocks: Vec<tl::enums::PageBlock> =
        vec![paragraph(rt_bold(static_text("services.updates_title")))];
    for (label, value) in &info_rows {
        blocks.push(paragraph(rt_concat(vec![
            rt_bold(&format!("{label}: ")),
            rt(value),
        ])));
    }
    let mut table_rows: Vec<Vec<(String, bool)>> =
        vec![vec![("Client".to_string(), true), ("Updated".to_string(), true)]];
    for (ts, agent) in &visible {
        table_rows.push(vec![(agent.clone(), false), (en_ago(Some(*ts), now), false)]);
    }
    blocks.push(divider());
    blocks.push(details(
        static_text("services.updates_list"),
        false,
        vec![table(table_rows)],
    ));
    if hidden > 0 {
        blocks.push(paragraph(rt(&tr(
            "services.updates_hidden",
            &[("count", &hidden)],
        ))));
    }
    edit_rich_message(ctx, event, blocks, Some(buttons.clone())).await?;
    Ok(())
}

async fn owner_guard(event: &CallbackEvent, service: &Service) -> anyhow::Result<bool> {
    let sender = event.sender_id();
    if is_owner(service, sender) || event.bot().is_admin(sender) {
        return Ok(true);
    }
    alert(event, static_text("services.not_yours")).await?;
    Ok(false)
}

async fn edit_unless_same(event: &CallbackEvent, message: String, buttons: InlineRows) -> HandlerResult {
    match event.edit(message).buttons(buttons).send().await {
        Err(err) if err.rpc_name() == Some("MESSAGE_NOT_MODIFIED") => Ok(()),
        result => {
            result?;
            Ok(())
        }
    }
}

pub async fn display_usage_chart(
    ctx: &Ctx,
    event: &CallbackEvent,
    service_code: &str,
    days: i64,
    page: usize,
) -> HandlerResult {
    let back = back_to_service(ctx, event.sender_id(), service_code).await;
    let outcome = render_usage_chart(ctx, event, service_code, days, page, &back).await;
    if let Err(err) = outcome {
        tracing::error!("usage chart failed code={service_code}: {err:#}");
        event
            .edit(static_text("services.chart_failed"))
            .buttons(vec![vec![InlineButton::inline(
                static_text("common.back_plain"),
                back,
            )]])
            .send()
            .await?;
    }
    Ok(())
}

async fn render_usage_chart(
    ctx: &Ctx,
    event: &CallbackEvent,
    service_code: &str,
    days: i64,
    page: usize,
    back: &str,
) -> anyhow::Result<()> {
    let Some(service) = find_service(ctx, service_code.parse().unwrap_or(-1)).await else {
        alert(event, static_text("services.not_found")).await?;
        return Ok(());
    };
    if !owner_guard(event, &service).await? {
        return Ok(());
    }
    let Some(info_panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        alert(event, static_text("shop.panel_not_found")).await?;
        return Ok(());
    };
    event
        .answer_text(static_text("services.loading_chart"))
        .send()
        .await?;
    let daily_points = fetch_daily_usage(&info_panel, require_panel_userid(&service)?, days).await?;
    let message = build_usage_chart_message(&service.username, service_code, &daily_points, days, page);
    let buttons = build_usage_chart_buttons(service_code, days, page, &daily_points, back);
    edit_unless_same(event, message, buttons).await
}

pub async fn display_usage_chart_day(
    ctx: &Ctx,
    event: &CallbackEvent,
    service_code: &str,
    day_iso: &str,
    days: i64,
    page: usize,
) -> HandlerResult {
    let back = back_to_service(ctx, event.sender_id(), service_code).await;
    let outcome = render_usage_chart_day(ctx, event, service_code, day_iso, days, page, &back).await;
    if let Err(err) = outcome {
        tracing::error!("usage chart day failed code={service_code}: {err:#}");
        event
            .edit(static_text("services.day_failed"))
            .buttons(vec![vec![InlineButton::inline(
                static_text("common.back_plain"),
                back,
            )]])
            .send()
            .await?;
    }
    Ok(())
}

async fn render_usage_chart_day(
    ctx: &Ctx,
    event: &CallbackEvent,
    service_code: &str,
    day_iso: &str,
    days: i64,
    page: usize,
    back: &str,
) -> anyhow::Result<()> {
    let Some(service) = find_service(ctx, service_code.parse().unwrap_or(-1)).await else {
        alert(event, static_text("services.not_found")).await?;
        return Ok(());
    };
    if !owner_guard(event, &service).await? {
        return Ok(());
    }
    let Some(info_panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        alert(event, static_text("shop.panel_not_found")).await?;
        return Ok(());
    };
    let day = chrono::NaiveDate::parse_from_str(day_iso.get(..10).unwrap_or(day_iso), "%Y-%m-%d")?;
    event
        .answer_text(static_text("services.loading_day"))
        .send()
        .await?;
    let node_points = fetch_day_node_usage(&info_panel, require_panel_userid(&service)?, day).await?;
    let message = build_day_detail_message(&service.username, service_code, day, &node_points);
    let buttons = build_day_detail_buttons(service_code, days, page, back);
    edit_unless_same(event, message, buttons).await
}
