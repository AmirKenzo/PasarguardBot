pub mod actions;
pub mod renew;
pub mod upgrades;

use crate::keyboards::registry::static_text;
use pgb_domain::repo::user as user_repo;
use pgb_services::Ctx;
use pgb_services::billing::direct_pay::cancel_pending_for_user;
use pgb_services::billing::user_state::{delete_data_many, get_step, set_data, set_step};

use crate::framework::{CallbackEvent, EventCommon, HandlerResult, stop_propagation};
use crate::shared::guards::callback_guards::notify_session_expired;

use super::guards::run_service_callback_guards;
use super::helpers::{alert, display_user_services, find_service, parse_code};
use super::search;
use super::states::{
    SEARCH_KEYS, SERVICE_SEARCH_AGAIN_CALLBACK, SERVICE_SEARCH_CLEAR_CALLBACK, SERVICE_SEARCH_OPEN_PREFIX,
    SERVICE_SEARCH_PAGE_PREFIX, SERVICE_SEARCH_RETURN_KEY, SERVICE_SEARCH_START_CALLBACK,
};
use super::subscription_views::{
    display_subscription_clients, display_subscription_links, display_usage_chart, display_usage_chart_day,
};

const STATIC_CALLBACKS: [&str; 6] = [
    "Confirm_buy_tamdid",
    "BackToServiceList",
    "BackToServiceListFromCredential",
    SERVICE_SEARCH_START_CALLBACK,
    SERVICE_SEARCH_AGAIN_CALLBACK,
    SERVICE_SEARCH_CLEAR_CALLBACK,
];

const PREFIXES: &[&str] = &[
    "TamdidVPN_",
    "SelectDurationGroupForTamdid:",
    "SelectPlanTamdid_",
    "confirm_purchase_tamdid_",
    "ApplyCodeTakhfifTamdid",
    "othersSubLinks:",
    "NextSubLinks:",
    "PrevSubLinks:",
    "showSubLink:",
    "get_single_links:",
    "get_xhttp_links:",
    "showClients:",
    "UsageChart:",
    "UsageChartDay:",
    "service_info:",
    "DeleteService:",
    "ConfirmDelete:",
    "ChangeLink:",
    "ChangeSub:",
    "KharidSize:",
    "upgSize@",
    "KharidZaman:",
    "upgTime@",
    "getQrcode:",
    "TransferConfig:",
    "PrevService:",
    "NextService:",
    SERVICE_SEARCH_PAGE_PREFIX,
    SERVICE_SEARCH_OPEN_PREFIX,
];

pub fn is_service_callback(data: &str) -> bool {
    if STATIC_CALLBACKS.contains(&data) {
        return true;
    }
    PREFIXES.iter().any(|prefix| data.starts_with(prefix))
}

async fn expired(event: &CallbackEvent) -> HandlerResult {
    notify_session_expired(event).await?;
    Ok(())
}

async fn step_is(ctx: &Ctx, user_id: i64, expected: &str) -> bool {
    get_step(ctx, user_id).await.as_deref() == Some(expected)
}

async fn set_page(ctx: &Ctx, user_id: i64, page: i64) {
    user_repo::update_user(&ctx.app.db, user_id, vec![("page", page.into())])
        .await
        .ok();
}

async fn current_page(ctx: &Ctx, user_id: i64) -> i64 {
    user_repo::read_user(&ctx.app.db, user_id)
        .await
        .ok()
        .flatten()
        .and_then(|user| user.page)
        .unwrap_or(1)
}

pub async fn handle_service_callback(ctx: &Ctx, event: &CallbackEvent) -> HandlerResult {
    let mut data = event.data_str();
    if !run_service_callback_guards(ctx, event, &data).await? {
        return Ok(());
    }
    let sender = event.sender_id();

    if let Some(code) = data.strip_prefix(SERVICE_SEARCH_OPEN_PREFIX) {
        let target = format!("service_info:{code}");
        set_data(ctx, sender, SERVICE_SEARCH_RETURN_KEY, "1").await;
        data = target;
    }

    if data == SERVICE_SEARCH_START_CALLBACK || data == SERVICE_SEARCH_AGAIN_CALLBACK {
        search::ask_query(ctx, event).await?;
    } else if let Some(page) = data.strip_prefix(SERVICE_SEARCH_PAGE_PREFIX) {
        search::open_page(ctx, event, page).await?;
    } else if data == SERVICE_SEARCH_CLEAR_CALLBACK {
        delete_data_many(ctx, sender, &SEARCH_KEYS).await;
        show_service_list(ctx, event).await?;
    } else if data.starts_with("TamdidVPN_") {
        cancel_pending_for_user(ctx, sender).await;
        renew::start_renewal(ctx, event, &data).await?;
    } else if data.starts_with("SelectDurationGroupForTamdid:") {
        renew::select_duration(ctx, event, &data).await?;
    } else if data.starts_with("SelectPlanTamdid_") {
        renew::select_plan(ctx, event, &data).await?;
    } else if data.starts_with("confirm_purchase_tamdid_") {
        renew::confirm_renewal(ctx, event, &data).await?;
    } else if data.starts_with("ApplyCodeTakhfifTamdid") {
        renew::request_discount_code(ctx, event).await?;
    } else if data == "Confirm_buy_tamdid" {
        renew::confirm_discounted_renewal(ctx, event).await?;
    } else if data.starts_with("PrevService:") || data.starts_with("NextService:") {
        if !step_is(ctx, sender, "SelectService").await {
            return expired(event).await;
        }
        let parts: Vec<&str> = data.split(':').collect();
        if parts.len() != 2 {
            event.respond(static_text("services.invalid_data")).send().await?;
            return stop_propagation();
        }
        let page = parts[1].parse::<i64>().unwrap_or(1);
        let next_page = if parts[0] == "PrevService" {
            page - 1
        } else {
            page + 1
        };
        set_page(ctx, sender, next_page).await;
        let page = current_page(ctx, sender).await;
        display_user_services(ctx, sender, page, Some(event)).await?;
    } else if data.starts_with("othersSubLinks:") {
        let code = data.split(':').nth(1).unwrap_or_default();
        display_subscription_links(ctx, event, code, 1, None).await?;
    } else if data.starts_with("NextSubLinks:") || data.starts_with("PrevSubLinks:") {
        let parts: Vec<&str> = data.split(':').collect();
        if parts.len() != 3 {
            alert(event, static_text("services.invalid_data_alert")).await?;
            return stop_propagation();
        }
        let page = parts[2].parse::<i64>().unwrap_or(1);
        let page = if parts[0] == "NextSubLinks" {
            page + 1
        } else {
            page - 1
        };
        display_subscription_links(ctx, event, parts[1], page, None).await?;
    } else if data.starts_with("showSubLink:") {
        show_sub_link(ctx, event, &data).await?;
    } else if data.starts_with("get_single_links:") {
        actions::send_single_links(ctx, event, &data).await?;
    } else if data.starts_with("get_xhttp_links:") {
        actions::send_xhttp_links(ctx, event, &data).await?;
    } else if data.starts_with("showClients:") {
        let code = data.split(':').nth(1).unwrap_or_default();
        display_subscription_clients(ctx, event, code).await?;
    } else if data.starts_with("UsageChart:") {
        let parts: Vec<&str> = data.split(':').collect();
        if parts.len() < 4 {
            alert(event, static_text("services.invalid_request")).await?;
            return stop_propagation();
        }
        let days = parts[2].parse::<i64>().unwrap_or(7).clamp(7, 30);
        let page = parts[3].parse::<i64>().unwrap_or(0).max(0) as usize;
        display_usage_chart(ctx, event, parts[1], days, page).await?;
    } else if data.starts_with("UsageChartDay:") {
        let parts: Vec<&str> = data.split(':').collect();
        if parts.len() < 3 {
            alert(event, static_text("services.invalid_request")).await?;
            return stop_propagation();
        }
        let days = parts.get(3).and_then(|raw| raw.parse::<i64>().ok()).unwrap_or(7);
        let page = parts
            .get(4)
            .and_then(|raw| raw.parse::<usize>().ok())
            .unwrap_or(0);
        display_usage_chart_day(ctx, event, parts[1], parts[2], days, page).await?;
    } else if let Some(code) = data.strip_prefix("service_info:") {
        actions::show_service_info(ctx, event, code).await?;
    } else if data == "BackToServiceList" || data == "BackToServiceListFromCredential" {
        if !search::return_to_results(ctx, event).await? {
            show_service_list(ctx, event).await?;
        }
    } else if data.starts_with("DeleteService:") {
        actions::request_delete(ctx, event, &data).await?;
    } else if data.starts_with("ConfirmDelete:") {
        actions::confirm_delete(ctx, event, &data).await?;
    } else if data.starts_with("ChangeLink:") {
        actions::change_link(ctx, event, &data).await?;
    } else if data.starts_with("ChangeSub:") {
        actions::change_sub(ctx, event, &data).await?;
    } else if data.starts_with("KharidSize:") {
        upgrades::open_volume_upgrade(ctx, event, &data).await?;
    } else if data.starts_with("upgSize@") {
        upgrades::apply_volume_upgrade(ctx, event, &data).await?;
    } else if data.starts_with("KharidZaman:") {
        upgrades::open_time_upgrade(ctx, event, &data).await?;
    } else if data.starts_with("upgTime@") {
        upgrades::apply_time_upgrade(ctx, event, &data).await?;
    } else if data.starts_with("getQrcode:") {
        actions::send_qr_code(ctx, event, &data).await?;
    } else if data.starts_with("TransferConfig:") {
        actions::request_transfer(ctx, event, &data).await?;
    }

    stop_propagation()
}

async fn show_service_list(ctx: &Ctx, event: &CallbackEvent) -> HandlerResult {
    let sender = event.sender_id();
    let page = current_page(ctx, sender).await;
    set_step(ctx, sender, "SelectService").await;
    display_user_services(ctx, sender, page, Some(event)).await
}

async fn show_sub_link(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let parts: Vec<&str> = data.split(':').collect();
    if parts.len() != 3 {
        alert(event, static_text("services.invalid_data_alert")).await?;
        return stop_propagation();
    }
    let service_code = parts[1];
    let index = parts[2].parse::<usize>().unwrap_or(usize::MAX);
    let outcome = async {
        let Some(service) = find_service(ctx, parse_code(service_code).unwrap_or(-1)).await else {
            alert(event, static_text("services.not_found")).await?;
            return anyhow::Ok(());
        };
        let Some(panel) = super::helpers::find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
            alert(event, static_text("shop.panel_not_found")).await?;
            return anyhow::Ok(());
        };
        let links =
            pgb_services::billing::panel_tools::fetch_menu_config_links(&panel, service.panel_userid).await;
        if index < links.len() {
            let page = (index / SUB_LINKS_PAGE_SIZE + 1) as i64;
            display_subscription_links(ctx, event, service_code, page, Some(index)).await?;
        } else {
            alert(event, static_text("services.link_missing")).await?;
        }
        anyhow::Ok(())
    };
    if let Err(err) = outcome.await {
        tracing::error!("showSubLink failed: {err:#}");
        event.edit(static_text("services.link_failed")).send().await?;
    }
    stop_propagation()
}

const SUB_LINKS_PAGE_SIZE: usize = super::helpers::SUB_LINKS_PAGE_LIMIT;
