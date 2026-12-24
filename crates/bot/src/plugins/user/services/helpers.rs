use crate::keyboards::registry::static_text;
use pgb_services::LogText;
use std::sync::Arc;

use grammers_tl_types as tl;
use pgb_core::i18n::tr;
use pgb_domain::format::dates::{DateInput, relative_time, time_date, timestamp_to_persian_expiry};
use pgb_domain::format::traffic::{PyNum, format_ip_limit, format_size, format_usage_progress_bar};
use pgb_domain::models::{Panels, Plan, Service, Settings, User};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::services::ServiceLookup;
use pgb_domain::repo::{
    keyboards as keyboards_repo, panels, plans, services, settings as settings_repo, user as user_repo,
};
use pgb_panel::models::UserResponse;
use pgb_services::Ctx;
use pgb_services::billing::direct_pay::{bot_text, current_text};
use pgb_services::billing::panel_tools::{build_tunnel_subscription_url, require_panel_userid};
use pgb_services::billing::renewal::{
    PanelUsage, compute_renewal_data_limit_bytes, compute_renewal_expire, days_left, is_fair_usage_plan,
    remaining_volume_bytes,
};
use pgb_services::billing::user_state::{get_data, get_step, set_data};
use pgb_services::subscriptions::links::resolve_subscription_display_urls;
use pgb_services::webapp::panel_settings::panel_display_mode;
use pgb_telegram::ParseMode;
use serde_json::Value;

use crate::framework::{CallbackEvent, EventCommon, HandlerResult, SendBuilder};
use crate::keyboards::buy::{buy_empty_list_button, ms_renew_back_button};
use crate::keyboards::common::chunk_rows;
use crate::keyboards::home::home_back_button;
use crate::keyboards::markup::{InlineButton, InlineRows, inline_markup};
use crate::shared::keyboards::plan_buttons::build_plan_inline_button;

use super::search::matching_services;
use super::states::{
    SERVICE_SEARCH_AGAIN_CALLBACK, SERVICE_SEARCH_CLEAR_CALLBACK, SERVICE_SEARCH_OPEN_PREFIX,
    SERVICE_SEARCH_PAGE_KEY, SERVICE_SEARCH_PAGE_LIMIT, SERVICE_SEARCH_PAGE_PREFIX,
    SERVICE_SEARCH_START_CALLBACK,
};

pub const SUB_LINKS_PAGE_LIMIT: usize = 10;
pub const BYTES_IN_GB: i64 = 1024 * 1024 * 1024;

pub fn value_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::String(text) => !text.is_empty(),
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        _ => true,
    }
}

pub fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

pub fn parse_code(raw: &str) -> Option<i64> {
    raw.trim().parse::<i64>().ok()
}

pub async fn find_user(ctx: &Ctx, user_id: i64) -> Option<User> {
    user_repo::read_user(&ctx.app.db, user_id).await.ok().flatten()
}

pub async fn find_service(ctx: &Ctx, code: i64) -> Option<Service> {
    match services::get_service(&ctx.app.db, code).await {
        ServiceLookup::Found(service) => Some(*service),
        ServiceLookup::Missing(_) => None,
    }
}

pub async fn find_panel(ctx: &Ctx, code: i64) -> Option<Panels> {
    panels::get_panel_by_code(&ctx.app.db, code).await.ok().flatten()
}

pub async fn find_settings(ctx: &Ctx) -> Option<Arc<Settings>> {
    settings_repo::get_settings(&ctx.app.db).await
}

pub async fn find_plan_for_volume(ctx: &Ctx, service: &Service) -> Option<Plan> {
    let size = service.package_size.filter(|size| *size != 0)?;
    let panel_code = service.in_panel?;
    plans::get_plan_by_volume_for_display(&ctx.app.db, size as f64 / BYTES_IN_GB as f64, panel_code).await
}

pub async fn is_fair_usage_service(ctx: &Ctx, service: &Service) -> bool {
    find_plan_for_volume(ctx, service)
        .await
        .is_some_and(|plan| is_fair_usage_plan(&plan))
}

pub fn is_test_service(service: &Service) -> bool {
    service.is_test == Some(true)
}

pub fn is_owner(service: &Service, user_id: i64) -> bool {
    service.id.unwrap_or(0) == user_id
}

pub async fn alert(event: &CallbackEvent, text: &str) -> HandlerResult {
    event.answer_alert(text).send().await?;
    Ok(())
}

/// Owner or admin may act on a service; returns true when access is denied (alert already sent).
pub async fn deny_unless_owner_or_admin(event: &CallbackEvent, service: &Service) -> anyhow::Result<bool> {
    let sender = event.sender_id();
    if !is_owner(service, sender) && !event.bot().is_admin(sender) {
        alert(event, static_text("services.not_yours")).await?;
        return Ok(true);
    }
    Ok(false)
}

pub async fn back_to_service(ctx: &Ctx, sender_id: i64, service_code: &str) -> String {
    let step = get_step(ctx, sender_id).await.unwrap_or_default();
    if step.starts_with("ToServiceAdmin:") {
        return format!("service_info_admin:{service_code}");
    }
    if value_truthy(&get_data(ctx, sender_id, "from_admin").await) {
        return format!("service_info_admin:{service_code}");
    }
    format!("service_info:{service_code}")
}

pub fn user_page_size(user: &User) -> (i64, i64) {
    let row_size = if user.service_buttons_per_row == 0 {
        1
    } else {
        user.service_buttons_per_row
    };
    let row_count = if user.service_button_rows == 0 {
        5
    } else {
        user.service_button_rows
    };
    (row_size, row_count)
}

pub fn build_service_text(service: &Service, panel_name: &str, user: &User) -> String {
    let mut identifier = if user.show_config_name {
        service.username.clone()
    } else {
        service.code.to_string()
    };
    if user.show_service_word {
        identifier = tr("services.default_name", &[("name", &identifier)]);
    }
    let mut parts = vec![identifier];
    if user.show_volume {
        if service.data_limit_reset_strategy != "no_reset" {
            let period_text = match service.data_limit_reset_strategy.as_str() {
                "day" => static_text("format.reset_day"),
                "week" => static_text("format.reset_week"),
                "month" => static_text("format.reset_month"),
                "year" => static_text("format.reset_year"),
                _ => static_text("format.unlimited"),
            };
            let per_limit = format_size(service.package_size.map(PyNum::Int), 0);
            parts.push(format!("{period_text} {per_limit}"));
        } else {
            parts.push(format_size(service.package_size.map(PyNum::Int), 1));
        }
    }
    if user.show_panel {
        parts.push(panel_name.to_string());
    }
    parts.join(" - ")
}

async fn send_or_edit(
    ctx: &Ctx,
    user_id: i64,
    reply: Option<&CallbackEvent>,
    text: &str,
    rows: InlineRows,
) -> HandlerResult {
    match reply {
        Some(event) => {
            event.edit(text).buttons(rows).send().await?;
        }
        None => {
            SendBuilder::new(ctx.tg.clone(), user_id, text)
                .buttons(rows)
                .send()
                .await?;
        }
    }
    Ok(())
}

fn panel_name_in(all_panels: &[Panels], panel_code: Option<i64>) -> String {
    all_panels
        .iter()
        .find(|panel| Some(panel.code) == panel_code)
        .map_or(tr("support_snapshot.unknown_panel", &[]), |panel| {
            panel.name.clone()
        })
}

pub async fn display_user_services(
    ctx: &Ctx,
    user_id: i64,
    current_page: i64,
    reply: Option<&CallbackEvent>,
) -> HandlerResult {
    let db = &ctx.app.db;
    let Some(user) = find_user(ctx, user_id).await else {
        return Ok(());
    };
    let (row_size, row_count) = user_page_size(&user);
    let limit = (row_size * row_count).clamp(1, 20);
    let row_size = usize::try_from(row_size).unwrap_or(1).max(1);

    let mut page = current_page.max(1);
    let (mut page_services, total) =
        services::get_user_services_paginated(db, user_id, page, limit, None, None).await;
    if total == 0 {
        let text = bot_text(ctx, user_id, "no_services_message").await;
        SendBuilder::new(ctx.tg.clone(), user_id, text)
            .buttons(vec![vec![buy_empty_list_button(ctx).await]])
            .send()
            .await?;
        return Ok(());
    }
    let num_pages = (total + limit - 1) / limit;
    if page > num_pages {
        page = num_pages;
        (page_services, _) =
            services::get_user_services_paginated(db, user_id, page, limit, None, None).await;
        user_repo::update_user(db, user_id, vec![("page", page.into())])
            .await
            .ok();
    }

    let all_panels = panels::get_all_panels(db).await.unwrap_or_default();
    let service_buttons: Vec<InlineButton> = page_services
        .iter()
        .map(|service| {
            let panel_name = panel_name_in(&all_panels, service.in_panel);
            InlineButton::inline(
                build_service_text(service, &panel_name, &user),
                format!("service_info:{}", service.code),
            )
        })
        .collect();
    let mut buttons = chunk_rows(&service_buttons, row_size);

    let mut navigation: Vec<InlineButton> = Vec::new();
    if page > 1 {
        navigation.push(InlineButton::inline(
            tr("my_services.prev_page", &[]),
            format!("PrevService:{page}"),
        ));
    }
    if page < num_pages {
        navigation.push(InlineButton::inline(
            tr("my_services.next_page", &[]),
            format!("NextService:{page}"),
        ));
    }
    if !navigation.is_empty() {
        buttons.push(navigation);
    }
    buttons.push(vec![InlineButton::inline(
        tr("my_services.search_button", &[]),
        SERVICE_SEARCH_START_CALLBACK,
    )]);
    if reply.is_some() {
        buttons.push(vec![home_back_button()]);
    }

    let intro = bot_text(ctx, user_id, "my_services_intro").await;
    let page_line = tr("my_services.page", &[("page", &page), ("pages", &num_pages)]);
    let message_text = tr(
        "services.list",
        &[("intro", &intro), ("total", &total), ("page", &page_line)],
    );
    send_or_edit(ctx, user_id, reply, &message_text, buttons).await
}

pub async fn display_user_service_search_results(
    ctx: &Ctx,
    user_id: i64,
    query: &str,
    page: i64,
    reply: Option<&CallbackEvent>,
) -> HandlerResult {
    let db = &ctx.app.db;
    let found = matching_services(services::get_services_reverse(db, user_id).await, query);
    let total = found.len();
    let pages = total.div_ceil(SERVICE_SEARCH_PAGE_LIMIT).max(1);
    let page = usize::try_from(page).unwrap_or(1).clamp(1, pages);
    set_data(ctx, user_id, SERVICE_SEARCH_PAGE_KEY, page as i64).await;

    let mut buttons: InlineRows = Vec::new();
    let text = if total == 0 {
        tr("my_services.search_none", &[("query", &query)])
    } else {
        let all_panels = panels::get_all_panels(db).await.unwrap_or_default();
        for service in found
            .iter()
            .skip((page - 1) * SERVICE_SEARCH_PAGE_LIMIT)
            .take(SERVICE_SEARCH_PAGE_LIMIT)
        {
            let label = tr(
                "my_services.search_item",
                &[
                    ("username", &service.username),
                    ("code", &service.code),
                    ("panel", &panel_name_in(&all_panels, service.in_panel)),
                ],
            );
            buttons.push(vec![InlineButton::inline(
                label.chars().take(100).collect::<String>(),
                format!("{SERVICE_SEARCH_OPEN_PREFIX}{}", service.code),
            )]);
        }
        let mut navigation = Vec::new();
        if page > 1 {
            navigation.push(InlineButton::inline(
                tr("my_services.search_prev", &[]),
                format!("{SERVICE_SEARCH_PAGE_PREFIX}{}", page - 1),
            ));
        }
        if page < pages {
            navigation.push(InlineButton::inline(
                tr("my_services.search_next", &[]),
                format!("{SERVICE_SEARCH_PAGE_PREFIX}{}", page + 1),
            ));
        }
        if !navigation.is_empty() {
            buttons.push(navigation);
        }
        tr(
            "my_services.search_results",
            &[
                ("query", &query),
                ("total", &total),
                ("page", &page),
                ("pages", &pages),
            ],
        )
    };
    buttons.push(vec![InlineButton::inline(
        tr("my_services.search_again", &[]),
        SERVICE_SEARCH_AGAIN_CALLBACK,
    )]);
    buttons.push(vec![InlineButton::inline(
        tr("my_services.all", &[]),
        SERVICE_SEARCH_CLEAR_CALLBACK,
    )]);

    match reply {
        Some(event) => event.edit(text).plain().buttons(buttons).send().await?,
        None => {
            SendBuilder::new(ctx.tg.clone(), user_id, text)
                .plain()
                .buttons(buttons)
                .send()
                .await?;
        }
    }
    Ok(())
}

pub async fn edit_service_view(
    ctx: &Ctx,
    event: &CallbackEvent,
    text: &str,
    rows: InlineRows,
    qr_url: Option<&str>,
) -> HandlerResult {
    match qr_url {
        Some(url) => edit_message_with_qr(ctx, event, text, url, &rows).await,
        None => {
            event.edit(text).buttons(rows).send().await?;
            Ok(())
        }
    }
}

async fn edit_message_with_qr(
    ctx: &Ctx,
    event: &CallbackEvent,
    text: &str,
    qr_url: &str,
    rows: &InlineRows,
) -> HandlerResult {
    let (message, entities) = ctx.tg.prepare_text(text, ParseMode::CustomMarkdown).await?;
    let peer = ctx.tg.resolve_peer(event.chat_id()).await?;
    let request = tl::functions::messages::EditMessage {
        no_webpage: false,
        invert_media: true,
        peer,
        id: event.message_id(),
        message: Some(message),
        media: Some(tl::enums::InputMedia::WebPage(tl::types::InputMediaWebPage {
            force_large_media: false,
            force_small_media: true,
            optional: true,
            url: qr_url.to_string(),
        })),
        reply_markup: Some(inline_markup(rows)),
        entities: Some(entities),
        schedule_date: None,
        schedule_repeat_period: None,
        quick_reply_shortcut_id: None,
        rich_message: None,
    };
    ctx.tg.invoke(request).await?;
    Ok(())
}

fn reset_period_text(strategy: &str) -> &'static str {
    match strategy {
        "day" => static_text("format.reset_day"),
        "week" => static_text("format.reset_week"),
        "month" => static_text("format.reset_month"),
        "year" => static_text("format.reset_year"),
        _ => static_text("services.reset_periodic"),
    }
}

pub async fn build_service_info_message_text(
    ctx: &Ctx,
    service: &Service,
    panel: &Panels,
    user: &UserResponse,
) -> (String, String) {
    let mut subscription_url = user.subscription_url.clone().unwrap_or_default();
    if !subscription_url.starts_with("http") {
        subscription_url = format!("{}{subscription_url}", panel.base_url);
    }
    let tunnel_url = build_tunnel_subscription_url(&subscription_url, panel.tunnel_url.as_deref());
    let (display_subscription_url, tunnel_url_text, primary_subscription_url) =
        resolve_subscription_display_urls(panel, &subscription_url, tunnel_url.as_deref());

    let data_limit = user.data_limit.unwrap_or(0);
    let used = user.used_traffic;
    let total_remain = data_limit - used;
    let status_value = match user.status.as_str() {
        "active" => static_text("services.status_active"),
        "expired" => static_text("services.status_expired"),
        "limited" => static_text("services.status_limited"),
        "disabled" => static_text("services.status_disabled"),
        "on-hold" => static_text("services.status_on_hold"),
        _ => static_text("services.status_unknown"),
    };

    let plan_type = match find_plan_for_volume(ctx, service).await {
        Some(plan) => Some(plan.plan_type),
        None => None,
    };
    let mut service_volume_text = format_size(Some(PyNum::Int(data_limit)), 0);
    let mut reset_info_line = String::new();
    if plan_type.as_deref() == Some("unlimited_volume") {
        service_volume_text = tr(
            "format.volume_fair_usage",
            &[("volume", &format_size(Some(PyNum::Int(data_limit)), 0))],
        );
    }
    let remaining_volume_text;
    if service.data_limit_reset_strategy != "no_reset" {
        let strategy = service.data_limit_reset_strategy.as_str();
        let now = chrono::Utc::now().timestamp();
        let expire = user.expire.map_or(0, |value| value.timestamp());
        let remaining_days = ((expire - now).max(0)) / 86_400;
        let total_possible = match strategy {
            "day" => data_limit * remaining_days,
            "week" => data_limit * (remaining_days / 7),
            "month" => data_limit * (remaining_days / 30),
            "year" => data_limit * (remaining_days / 365),
            _ => data_limit,
        };
        let period_text = reset_period_text(strategy);
        if plan_type.as_deref() != Some("unlimited_volume") {
            service_volume_text = format!("{} ({period_text})", format_size(Some(PyNum::Int(data_limit)), 1));
        }
        remaining_volume_text = format_size(Some(PyNum::Int(data_limit - used)), 2);
        let reset_fa = reset_period_text(strategy);
        reset_info_line = tr(
            "services.reset_info",
            &[
                ("period", &reset_fa),
                ("total", &format_size(Some(PyNum::Int(total_possible)), 1)),
            ],
        );
    } else {
        remaining_volume_text = format_size(Some(PyNum::Int(total_remain)), 2);
    }

    let ip_limit_text = format_ip_limit(Some(service.ip_limit));
    let expire_ts = user.expire.map(|value| value.timestamp());
    let expiry_date_value = expire_ts
        .and_then(|ts| timestamp_to_persian_expiry(DateInput::Timestamp(ts as f64)).ok())
        .unwrap_or_default();
    let start_date_line = service
        .period_start
        .and_then(|ts| time_date(Some(DateInput::Timestamp(ts as f64))).ok())
        .map(|start| tr("services.start_date", &[("date", &start.j)]))
        .unwrap_or_default();
    let last_connection_value = user
        .online_at
        .map(|value| relative_time(Some(DateInput::Timestamp(value.timestamp() as f64))))
        .unwrap_or_default();
    let edit_at_value = user
        .edit_at
        .map(|value| relative_time(Some(DateInput::Timestamp(value.timestamp() as f64))))
        .unwrap_or_default();
    let lifetime = user.lifetime_used_traffic.unwrap_or(0);

    let template = current_text(ctx, "service_info_message").await;
    let usage_bar = format_usage_progress_bar(Some(used), Some(data_limit), 10);
    let text = template
        .replace("{status}", status_value)
        .replace("{ip_limit}", &ip_limit_text)
        .replace("{plan_name}", &panel.name)
        .replace("{service_code}", &service.code.to_string())
        .replace("{config_name}", &service.username)
        .replace("{used_volume}", &format_size(Some(PyNum::Int(used)), 2))
        .replace(
            "{lifetime_used_traffic}",
            &format_size(Some(PyNum::Int(lifetime)), 2),
        )
        .replace("{usage_progress}", &usage_bar)
        .replace("{remaining_volume}", &remaining_volume_text)
        .replace("{total_volume}", &service_volume_text)
        .replace("{reset_info}", &reset_info_line)
        .replace("{start_date}", &start_date_line)
        .replace("{expiry_date}", &expiry_date_value)
        .replace(
            "{last_connection}",
            &if last_connection_value.is_empty() {
                String::new()
            } else {
                tr("services.last_connection", &[("time", &last_connection_value)])
            },
        )
        .replace(
            "{edit_at}",
            &if edit_at_value.is_empty() {
                String::new()
            } else {
                tr("services.last_edit", &[("time", &edit_at_value)])
            },
        )
        .replace("{BOT_TAG}", &ctx.app.config.bot_tag)
        .replace("{subscription_url}", &display_subscription_url)
        .replace("{tunnel_subscription_url}", &tunnel_url_text);
    (text, primary_subscription_url)
}

pub fn preview_days_after_renewal(panel: &Panels, user: Option<&UserResponse>, plan: &Plan) -> i64 {
    let current = user.and_then(|user| user.expire.map(|value| value.timestamp()));
    days_left(compute_renewal_expire(panel, current, plan), plan.duration)
}

/// `None` is unlimited.
pub fn preview_remaining_after_renewal(
    panel: &Panels,
    user: &UserResponse,
    plan: &Plan,
) -> (Option<i64>, Option<i64>) {
    let usage = PanelUsage::from(user);
    let is_limited = |limit: Option<i64>| limit.is_some_and(|limit| limit > 0);
    let current = is_limited(usage.data_limit).then(|| remaining_volume_bytes(&usage));
    let (new_limit, reset_usage) = compute_renewal_data_limit_bytes(panel, &usage, plan);
    let new = is_limited(Some(new_limit)).then(|| {
        if reset_usage {
            new_limit
        } else {
            current.unwrap_or(0) + pgb_domain::format::conversions::gigabytes_to_bytes(plan.storage)
        }
    });
    (current, new)
}

pub fn remaining_volume_text(remaining: Option<i64>) -> String {
    remaining.map_or_else(
        || static_text("format.unlimited").to_string(),
        |bytes| format_size(Some(PyNum::Int(bytes)), 0),
    )
}

pub async fn fetch_panel_user(panel: &Panels, service: &Service) -> anyhow::Result<UserResponse> {
    let client = pgb_services::billing::panel_tools::panel_client(panel);
    client
        .get_user_by_id(require_panel_userid(service)?)
        .await
        .map_err(Into::into)
}

pub fn display_mode_of(panel: Option<&Panels>) -> String {
    panel.map_or_else(|| "classic".to_string(), panel_display_mode)
}

pub async fn generate_volume_buttons_tamdid(
    ctx: &Ctx,
    config_code: i64,
    duration_group: Option<&[i64]>,
    sender_id: Option<i64>,
) -> InlineRows {
    let db = &ctx.app.db;
    let Some(service) = find_service(ctx, config_code).await else {
        return vec![vec![InlineButton::inline(
            static_text("services.panels_failed"),
            "error",
        )]];
    };
    let Some(panel_code) = service.in_panel else {
        return vec![vec![InlineButton::inline(
            static_text("services.panels_failed"),
            "error",
        )]];
    };
    let mut all_plans = plans::get_all_plans(db, Some(panel_code), None).await;
    if let Some(group) = duration_group {
        all_plans.retain(|plan| group.contains(&plan.duration));
    }
    if all_plans.is_empty() {
        return vec![vec![InlineButton::inline(
            static_text("services.no_panel_plan"),
            "no_plans",
        )]];
    }

    let current_plan_type = match find_plan_for_volume(ctx, &service).await {
        Some(plan) => Some(plan.plan_type),
        None => None,
    };
    let filtered: Vec<Plan> = match &current_plan_type {
        Some(kind) => all_plans
            .into_iter()
            .filter(|plan| &plan.plan_type == kind)
            .collect(),
        None => all_plans,
    };
    if filtered.is_empty() {
        return vec![vec![InlineButton::inline(
            static_text("services.no_similar_plan"),
            "no_compatible_plans",
        )]];
    }

    let panel = find_panel(ctx, panel_code).await;
    let mut sorted = filtered;
    sorted.sort_by(|a, b| a.storage.total_cmp(&b.storage));
    let mut rows: InlineRows = Vec::new();
    for plan in &sorted {
        let callback = format!("SelectPlanTamdid_{}", plan.id);
        rows.push(vec![build_plan_inline_button(
            plan,
            panel.as_ref(),
            callback,
            "tamdid",
        )]);
    }
    let back_data = match sender_id {
        Some(sender) => back_to_service(ctx, sender, &config_code.to_string()).await,
        None => format!("service_info:{config_code}"),
    };
    rows.push(vec![ms_renew_back_button(ctx, back_data).await]);
    rows
}

pub async fn check_user_balance(ctx: &Ctx, user_id: i64, required_amount: i64) -> (bool, String) {
    let Some(user) = find_user(ctx, user_id).await else {
        return (false, tr("reseller.user_not_found", &[]));
    };
    let balance = user.amount.unwrap_or(0);
    if balance < 0 {
        return (false, tr("services.negative_balance", &[]));
    }
    if balance < required_amount {
        let message = tr(
            "services.balance_needed",
            &[("amount", &fmt_int_commas(required_amount))],
        );
        return (false, message);
    }
    (true, tr("services.balance_enough", &[]))
}

pub async fn create_balance_button(ctx: &Ctx) -> InlineRows {
    let label = keyboards_repo::get_button_text(
        &ctx.app.db,
        "bt.menu_add_balance",
        Some(static_text("buttons.bt.menu_add_balance")),
    )
    .await;
    vec![vec![InlineButton::inline(label, "back_to_balance")]]
}

pub fn plan_name_with_limit(plan: &Plan, bracket: bool) -> String {
    let plan_name = pgb_domain::format::conversions::convert_storage(
        PyNum::Float(plan.storage),
        Some(&plan.plan_type),
        Some(&plan.data_limit_reset_strategy),
        false,
    );
    if plan.ip_limit > 0 {
        if bracket {
            tr(
                "services.plan_users_bracket",
                &[("plan", &plan_name), ("count", &plan.ip_limit)],
            )
        } else {
            tr(
                "services.plan_users",
                &[("plan", &plan_name), ("count", &plan.ip_limit)],
            )
        }
    } else {
        plan_name
    }
}

pub fn date_stamps() -> (String, String) {
    match pgb_domain::format::dates::time_date(None) {
        Ok(date) => (date.mf, date.jf),
        Err(_) => (String::new(), String::new()),
    }
}

pub async fn log_other(ctx: &Ctx, log: LogText) {
    ctx.enqueue_log_markdown("other", log).await;
}
