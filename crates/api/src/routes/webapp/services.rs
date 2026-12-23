use pgb_core::i18n::fa;
use pgb_services::LogText;
use std::cmp::Reverse;

use axum::extract::State;
use chrono::{Local, TimeZone, Utc};
use pgb_core::time::now_secs;
use pgb_domain::format::time_date;
use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::services::ServiceLookup;
use pgb_domain::repo::{panels, plans, services, settings as settings_repo};
use pgb_panel::client::PageParams;
use pgb_panel::models::{ProxyTable, UserModify, UserResponse, UserSubscriptionUpdateSchema};
use pgb_panel::{DateTimeOrInt, PanelDateTime};
use pgb_services::billing::panel_tools::{fetch_menu_config_links, panel_client};
use pgb_services::payments::support::{log_type, py_str, truthy};
use pgb_services::webapp::config_links::{config_link_display_name, fetch_service_config_links};
use pgb_services::webapp::panel_settings::panel_button_enabled;

use super::auth::{Outcome, Rejection, authenticate, reply};
use crate::extract::{Body, Caller};
use crate::models::webapp::auth::WebAppChangeResponse;
use crate::models::webapp::common::{ServiceButtons, ServiceStatus};
use crate::models::webapp::services::{
    PanelGroupItem, WebAppChangeLinkRequest, WebAppChangeSubscriptionRequest, WebAppClientItem,
    WebAppClientsRequest, WebAppClientsResponse, WebAppConfigLinkItem, WebAppConfigLinksRequest,
    WebAppConfigLinksResponse, WebAppServiceDetailRequest, WebAppServiceDetailResponse,
    WebAppServicesRequest, WebAppServicesResponse,
};
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

pub use crate::auth::webapp::GENERIC_ERROR;

pub fn router() -> Router {
    Router::new()
        .post("/webapp/services", get_webapp_services)
        .post("/webapp/services/detail", get_webapp_service_detail)
        .post("/webapp/services/config-links", get_webapp_config_links)
        .post("/webapp/services/clients", get_webapp_service_clients)
        .post("/webapp/change_link", change_user_link)
        .post("/webapp/change_sub", change_user_subscription)
}

pub fn is_test(service: &Service) -> bool {
    service.is_test == Some(true)
}

pub fn panel_userid(service: &Service) -> Outcome<i64> {
    service
        .panel_userid
        .ok_or_else(|| Rejection::user(fa("api_services.panel_user_id_missing")))
}

pub async fn owned_service(state: &ApiState, code: i64, user_id: i64) -> Option<Service> {
    match services::get_service(&state.app.db, code).await {
        ServiceLookup::Found(service) if service.id == Some(user_id) => Some(*service),
        _ => None,
    }
}

pub async fn service_panel(state: &ApiState, service: &Service) -> Outcome<Option<Panels>> {
    Ok(match service.in_panel {
        Some(code) => panels::get_panel_by_code(&state.app.db, code).await?,
        None => None,
    })
}

pub async fn resolve_owned_service(state: &ApiState, code: i64, user_id: i64) -> Outcome<(Service, Panels)> {
    let service = owned_service(state, code, user_id)
        .await
        .ok_or_else(|| Rejection::user(fa("api_services.service_not_found")))?;
    let panel = service_panel(state, &service)
        .await?
        .ok_or_else(|| Rejection::user(fa("api_services.panel_not_found")))?;
    Ok((service, panel))
}

pub async fn is_fair_usage_service(state: &ApiState, service: &Service, panel_code: i64) -> bool {
    let Some(size) = service.package_size.filter(|size| *size != 0) else {
        return false;
    };
    plans::get_plan_by_volume_for_display(&state.app.db, size as f64 / 1024f64.powi(3), panel_code)
        .await
        .is_some_and(|plan| plan.plan_type == "fair_usage" || plan.plan_type == "fair")
}

pub async fn service_buttons(state: &ApiState, service: &Service, panel: &Panels) -> ServiceButtons {
    let Some(settings) = settings_repo::get_settings(&state.app.db).await else {
        return ServiceButtons::default();
    };
    let test = is_test(service);
    let fair_usage = is_fair_usage_service(state, service, panel.code).await;
    let flag = |key: &str| settings.flag(key);
    let button = |key: &str| panel_button_enabled(panel, key);
    ServiceButtons {
        copy_link: flag("copy_link_mode") && button("btn_copy_link"),
        change_link: flag("change_link_mode") && button("btn_change_link"),
        change_sub: flag("sub_mode") && button("btn_change_sub"),
        tamdid: flag("tamdid_mode") && button("btn_tamdid") && !test,
        extend_time: flag("extension_mode") && button("btn_zaman") && !test,
        extra_volume: flag("upg_mode") && button("btn_hajm") && !fair_usage && !test,
        qr: flag("qr_mode") && button("btn_qr"),
        other_links: flag("other_links_mode") && button("btn_other_links"),
        transfer_config: flag("transfer_config_mode") && button("btn_transfer"),
        client_list: flag("client_list_mode") && button("btn_clients"),
        usage_chart: flag("usage_chart_mode") && button("btn_usage_chart"),
    }
}

pub async fn ensure_service_action(
    state: &ApiState,
    service: &Service,
    panel: &Panels,
    action: &str,
) -> Outcome<()> {
    let buttons = service_buttons(state, service, panel).await;
    let enabled = match action {
        "change_link" => buttons.change_link,
        "change_sub" => buttons.change_sub,
        "tamdid" => buttons.tamdid,
        "transfer_config" => buttons.transfer_config,
        "client_list" => buttons.client_list,
        "extend_time" => buttons.extend_time,
        "extra_volume" => buttons.extra_volume,
        "usage_chart" => buttons.usage_chart,
        _ => false,
    };
    if enabled {
        Ok(())
    } else {
        Err(Rejection::user(fa("api_services.action_disabled")))
    }
}

pub fn py_timestamp(value: &PanelDateTime) -> i64 {
    if value.is_aware() {
        return value.timestamp();
    }
    Local
        .from_local_datetime(&value.naive_local())
        .earliest()
        .map_or_else(|| value.timestamp(), |local| local.timestamp())
}

pub fn expire_timestamp(value: &DateTimeOrInt) -> i64 {
    match value {
        DateTimeOrInt::Int(seconds) => *seconds,
        DateTimeOrInt::DateTime(value) => py_timestamp(value),
    }
}

fn absolute_subscription_url(panel: &Panels, url: Option<&str>) -> String {
    match url {
        None => "None".to_string(),
        Some(url) if !url.is_empty() && !url.starts_with("http") => {
            format!("{}{url}", panel.base_url)
        }
        Some(url) => url.to_string(),
    }
}

async fn services_from_db(
    state: &ApiState,
    user_services: &[Service],
    hide_panel_name: bool,
) -> Outcome<Vec<ServiceStatus>> {
    let all_panels = panels::get_all_panels(&state.app.db).await?;
    let now = now_secs();
    Ok(user_services
        .iter()
        .map(|service| {
            let panel = service
                .in_panel
                .filter(|code| *code != 0)
                .and_then(|code| all_panels.iter().find(|panel| panel.code == code));
            let expired = service.expiration_time.is_some_and(|ts| ts < now);
            ServiceStatus {
                code: service.code.to_string(),
                username: service.username.clone(),
                panel_name: if hide_panel_name {
                    None
                } else {
                    panel.map(|panel| panel.name.clone())
                },
                status: Some(if expired { "expired" } else { "active" }.to_string()),
                total_traffic_bytes: service.package_size.unwrap_or(0),
                expiration_timestamp: service.expiration_time.filter(|ts| *ts != 0),
                ..ServiceStatus::default()
            }
        })
        .collect())
}

fn total_pages(total: i64, limit: i64) -> i64 {
    if limit > 0 { (total + limit - 1) / limit } else { 0 }
}

pub async fn build_services_payload(
    state: &ApiState,
    user_id: i64,
    request: &WebAppServicesRequest,
) -> Outcome<WebAppServicesResponse> {
    let db = &state.app.db;
    let (page, limit) = (request.page, request.limit);
    let search = request.search.as_deref();
    let grouping = settings_repo::get_settings(db)
        .await
        .is_some_and(|settings| settings.flag("panel_grouping_mode"));

    if grouping && request.panel_code.is_none() {
        let counts = services::get_user_service_panel_counts(db, user_id).await;
        let all_panels = panels::get_all_panels(db).await?;
        let mut groups: Vec<PanelGroupItem> = counts
            .into_iter()
            .map(|(code, count)| PanelGroupItem {
                panel_code: code,
                panel_name: all_panels.iter().find(|panel| panel.code == code).map_or_else(
                    || fa("api_services.deleted_panel_name").to_string(),
                    |panel| panel.name.clone(),
                ),
                service_count: count,
            })
            .collect();
        groups.sort_by_key(|group| Reverse(group.service_count));
        return Ok(WebAppServicesResponse {
            ok: true,
            services: None,
            total: groups.iter().map(|group| group.service_count).sum(),
            page: 1,
            limit,
            total_pages: 1,
            grouping_enabled: true,
            panel_groups: Some(groups),
            error: None,
        });
    }

    let (found, total) =
        services::get_user_services_paginated(db, user_id, page, limit, search, request.panel_code).await;
    let items = services_from_db(state, &found, grouping).await?;
    Ok(WebAppServicesResponse {
        ok: true,
        services: Some(items),
        total,
        page,
        limit,
        total_pages: total_pages(total, limit),
        grouping_enabled: grouping,
        panel_groups: None,
        error: None,
    })
}

async fn get_webapp_services(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppServicesRequest>,
) -> Json<WebAppServicesResponse> {
    let outcome = async {
        let user_id = authenticate(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        build_services_payload(&state, user_id, &request).await
    }
    .await;
    reply(outcome, "Webapp get_webapp_services", GENERIC_ERROR)
}

fn reset_info(
    service: &Service,
    user: &UserResponse,
    total_traffic: i64,
) -> anyhow::Result<(Option<String>, Option<i64>)> {
    let strategy = if service.data_limit_reset_strategy.is_empty() {
        "no_reset"
    } else {
        service.data_limit_reset_strategy.as_str()
    };
    let divisor = match strategy {
        "day" => 1,
        "week" => 7,
        "month" => 30,
        "year" => 365,
        _ => return Ok((None, None)),
    };
    let Some(expire) = &user.expire else {
        return Ok((None, None));
    };
    if total_traffic <= 0 {
        return Ok((None, None));
    }
    let DateTimeOrInt::DateTime(expire) = expire else {
        anyhow::bail!("'int' object has no attribute 'tzinfo'");
    };
    let micros = if expire.is_aware() {
        (expire.to_utc() - Utc::now()).num_microseconds()
    } else {
        (expire.naive_local() - Local::now().naive_local()).num_microseconds()
    }
    .unwrap_or(0);
    let remaining_days = micros.div_euclid(86_400_000_000).max(0);
    Ok((
        Some(strategy.to_string()),
        Some(total_traffic * (remaining_days / divisor)),
    ))
}

fn helper_subscription_url(panel: &Panels, subscription_url: Option<&str>) -> Option<String> {
    let tunnel = panel.tunnel_url.as_deref().filter(|url| !url.is_empty())?;
    let url = subscription_url?;
    let tunnel = tunnel.trim_end_matches('/');
    if url.starts_with("http") {
        let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
        let location = after_scheme.split(['?', '#']).next().unwrap_or("");
        let path = location.find('/').map_or("", |index| &location[index..]);
        let path = if path.is_empty() { "/" } else { path };
        Some(format!("{tunnel}{path}"))
    } else if url.starts_with('/') {
        Some(format!("{tunnel}{url}"))
    } else {
        Some(format!("{tunnel}/{url}"))
    }
}

async fn panel_service_detail(service: &Service, panel: &Panels) -> anyhow::Result<ServiceStatus> {
    let panel_userid = service
        .panel_userid
        .ok_or_else(|| anyhow::anyhow!(fa("api_services.panel_user_id_missing")))?;
    let client = panel_client(panel);
    let user = async { anyhow::Ok(client.get_user_by_id(panel_userid).await?) };
    let links = async {
        Ok(match fetch_service_config_links(service, panel).await {
            Ok(links) => links,
            Err(_) => fetch_menu_config_links(panel, Some(panel_userid)).await,
        })
    };
    let (user, single_links) = tokio::try_join!(user, links)?;

    let subscription_url = user
        .subscription_url
        .as_deref()
        .map(|url| {
            if !url.is_empty() && !url.starts_with("http") {
                let base = panel.base_url.trim_end_matches('/');
                if url.starts_with('/') {
                    format!("{base}{url}")
                } else {
                    format!("{base}/{url}")
                }
            } else {
                url.to_string()
            }
        })
        .filter(|url| !url.is_empty());
    let helper_url = helper_subscription_url(panel, subscription_url.as_deref());

    let used = user.used_traffic;
    let total = user.data_limit.unwrap_or(0);
    let (reset_strategy, total_possible) = reset_info(service, &user, total)?;
    let status = user.status.as_str().to_lowercase();
    Ok(ServiceStatus {
        code: service.code.to_string(),
        username: service.username.clone(),
        panel_name: Some(panel.name.clone()),
        status: Some(status).filter(|status| !status.is_empty()),
        used_traffic_bytes: used,
        remaining_traffic_bytes: total - used,
        total_traffic_bytes: total,
        expiration_timestamp: user.expire.as_ref().map(expire_timestamp),
        subscription_url,
        ip_limit: Some(service.ip_limit),
        helper_subscription_url: helper_url,
        config_value: Some(0),
        lifetime_used_traffic: Some(user.lifetime_used_traffic.unwrap_or(0)),
        last_connection: user.online_at.as_ref().map(py_timestamp),
        last_edit: user.edit_at.as_ref().map(py_timestamp),
        period_start_timestamp: service.period_start,
        reset_strategy,
        total_possible_traffic: total_possible,
        single_config_links: single_links,
    })
}

async fn build_service_detail(service: &Service, panel: &Panels) -> ServiceStatus {
    match panel_service_detail(service, panel).await {
        Ok(detail) => detail,
        Err(err) => {
            tracing::warn!("service detail fetch failed for service={}: {err}", service.code);
            ServiceStatus {
                code: service.code.to_string(),
                username: service.username.clone(),
                panel_name: Some(panel.name.clone()),
                ip_limit: Some(service.ip_limit),
                ..ServiceStatus::default()
            }
        }
    }
}

async fn get_webapp_service_detail(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppServiceDetailRequest>,
) -> Json<WebAppServiceDetailResponse> {
    let outcome = async {
        let user_id = authenticate(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let (service, panel) = resolve_owned_service(&state, request.code, user_id).await?;
        let buttons = service_buttons(&state, &service, &panel).await;
        let detail = build_service_detail(&service, &panel).await;
        Ok(WebAppServiceDetailResponse {
            ok: true,
            service: Some(detail),
            buttons: Some(buttons),
            error: None,
        })
    }
    .await;
    reply(outcome, "Webapp get_webapp_service_detail", GENERIC_ERROR)
}

async fn get_webapp_config_links(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppConfigLinksRequest>,
) -> Json<WebAppConfigLinksResponse> {
    let outcome = async {
        let user_id = authenticate(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let (service, panel) = resolve_owned_service(&state, request.code, user_id).await?;
        let links = fetch_service_config_links(&service, &panel).await?;
        if links.is_empty() {
            return Err(Rejection::user(fa("api_services.no_links")));
        }
        let items: Vec<WebAppConfigLinkItem> = links
            .iter()
            .enumerate()
            .map(|(index, link)| WebAppConfigLinkItem {
                index: index as i64,
                name: config_link_display_name(link, index),
                url: link.clone(),
            })
            .collect();
        Ok(WebAppConfigLinksResponse {
            ok: true,
            total: items.len() as i64,
            links: items,
            page: 1,
            total_pages: 1,
            error: None,
        })
    }
    .await;
    let context = format!("config-links for service={}", request.code);
    reply(outcome, &context, fa("api_services.config_links_failed"))
}

fn extra_text(update: &UserSubscriptionUpdateSchema, key: &str) -> Option<String> {
    update.extra.get(key).filter(|value| truthy(value)).map(py_str)
}

fn parse_client_update(update: &UserSubscriptionUpdateSchema) -> WebAppClientItem {
    let user_agent = update.user_agent.trim().to_string();
    let ip_address = update
        .ip
        .clone()
        .filter(|ip| !ip.is_empty())
        .or_else(|| extra_text(update, "client_ip"))
        .or_else(|| extra_text(update, "ip_address"))
        .or_else(|| extra_text(update, "request_ip"));
    let hwid = update
        .hwid
        .clone()
        .filter(|hwid| !hwid.is_empty())
        .or_else(|| extra_text(update, "device_id"))
        .or_else(|| extra_text(update, "device_hwid"));
    let parts: Vec<&str> = user_agent
        .split('/')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    let first_word = |index: usize| {
        parts
            .get(index)
            .and_then(|part| part.split_whitespace().next())
            .map(str::to_string)
    };
    WebAppClientItem {
        created_at: py_timestamp(&update.created_at),
        app_name: parts.first().map(|part| part.to_string()),
        version: first_word(1),
        platform: first_word(2),
        user_agent: Some(user_agent).filter(|ua| !ua.is_empty()),
        ip_address,
        hwid,
    }
}

async fn get_webapp_service_clients(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppClientsRequest>,
) -> Json<WebAppClientsResponse> {
    let outcome = async {
        let user_id = authenticate(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let (service, panel) = resolve_owned_service(&state, request.code, user_id).await?;
        ensure_service_action(&state, &service, &panel, "client_list").await?;
        let updates = panel_client(&panel)
            .get_user_sub_update_list_by_username(&service.username, &PageParams::default())
            .await
            .map_err(anyhow::Error::from)?;
        Ok(WebAppClientsResponse {
            ok: true,
            clients: updates
                .updates
                .unwrap_or_default()
                .iter()
                .map(parse_client_update)
                .collect(),
            error: None,
        })
    }
    .await;
    reply(outcome, "Webapp get_webapp_service_clients", GENERIC_ERROR)
}

async fn changeable_service(
    state: &ApiState,
    code: i64,
    user_id: i64,
    action: &str,
) -> Outcome<(Service, Panels)> {
    let service = owned_service(state, code, user_id)
        .await
        .ok_or_else(|| Rejection::user(fa("api_services.service_not_found")))?;
    if is_test(&service) {
        return Err(Rejection::user(fa("api_services.test_not_changeable")));
    }
    let panel = service_panel(state, &service)
        .await?
        .ok_or_else(|| Rejection::user(fa("api_services.panel_not_found")))?;
    ensure_service_action(state, &service, &panel, action).await?;
    Ok((service, panel))
}

async fn log_link_change(
    state: &ApiState,
    key: &str,
    user_id: i64,
    panel: &Panels,
    code: i64,
    new_link: &str,
) -> Outcome<()> {
    let stamp = time_date(None).map_err(anyhow::Error::from)?;
    let log = LogText::t(
        key,
        &[
            ("user_id", &user_id),
            ("date", &stamp.mf),
            ("jalali_date", &stamp.jf),
            ("panel_code", &panel.code),
            ("code", &code),
            ("link", &new_link),
        ],
    );
    state.enqueue_log_markdown(log_type::OTHER, log).await;
    Ok(())
}

async fn change_user_link(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppChangeLinkRequest>,
) -> Json<WebAppChangeResponse> {
    let outcome = async {
        let user_id = authenticate(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let (service, panel) = changeable_service(&state, request.code, user_id, "change_link").await?;
        let modify = UserModify {
            proxy_settings: Some(ProxyTable::default()),
            ..UserModify::default()
        };
        let revoked = panel_client(&panel)
            .modify_user_by_id(panel_userid(&service)?, &modify)
            .await
            .map_err(anyhow::Error::from)?;
        let new_link = absolute_subscription_url(&panel, revoked.subscription_url.as_deref());
        log_link_change(
            &state,
            "admin_logs.webapp_link_changed",
            user_id,
            &panel,
            request.code,
            &new_link,
        )
        .await?;
        Ok(WebAppChangeResponse {
            ok: true,
            ..WebAppChangeResponse::default()
        })
    }
    .await;
    reply(outcome, "Webapp change_user_link", GENERIC_ERROR)
}

async fn change_user_subscription(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppChangeSubscriptionRequest>,
) -> Json<WebAppChangeResponse> {
    let outcome = async {
        let user_id = authenticate(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let (service, panel) = changeable_service(&state, request.code, user_id, "change_sub").await?;
        let revoked = panel_client(&panel)
            .revoke_user_subscription_by_username(&service.username)
            .await
            .map_err(anyhow::Error::from)?;
        let subscription_url = revoked.subscription_url.as_deref().map(|url| {
            if !url.is_empty() && !url.starts_with("http") {
                format!("{}{url}", panel.base_url)
            } else {
                url.to_string()
            }
        });
        log_link_change(
            &state,
            "admin_logs.webapp_subscription_changed",
            user_id,
            &panel,
            request.code,
            subscription_url.as_deref().unwrap_or("None"),
        )
        .await?;
        Ok(WebAppChangeResponse {
            ok: true,
            subscription_url,
            ..WebAppChangeResponse::default()
        })
    }
    .await;
    reply(outcome, "Webapp change_user_subscription", GENERIC_ERROR)
}
