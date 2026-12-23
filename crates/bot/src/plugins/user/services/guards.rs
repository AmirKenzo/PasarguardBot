use crate::keyboards::registry::static_text;
use pgb_domain::models::{Panels, Service, Settings};
use pgb_services::Ctx;
use pgb_services::billing::panel_tools::panel_client;
use pgb_services::webapp::panel_settings::{
    panel_button_enabled, panel_has_time_plans, panel_has_volume_plans,
};

use crate::framework::{CallbackEvent, EventCommon};

use super::helpers::{alert, find_panel, find_service, find_settings, is_fair_usage_service, is_owner};

pub const TAMDID_FLOW_PREFIXES: [&str; 6] = [
    "TamdidVPN_",
    "SelectDurationGroupForTamdid:",
    "SelectPlanTamdid_",
    "confirm_purchase_tamdid_",
    "ApplyCodeTakhfifTamdid",
    "Confirm_buy_tamdid",
];

const SERVICE_GUARD_PREFIXES: [&str; 19] = [
    "ChangeLink:",
    "ChangeSub:",
    "KharidSize:",
    "upgSize@",
    "KharidZaman:",
    "upgTime@",
    "getQrcode:",
    "TransferConfig:",
    "othersSubLinks:",
    "NextSubLinks:",
    "PrevSubLinks:",
    "showSubLink:",
    "get_single_links:",
    "get_xhttp_links:",
    "showClients:",
    "UsageChart:",
    "UsageChartDay:",
    "DeleteService:",
    "ConfirmDelete:",
];

const ADMIN_ONLY_PREFIXES: [&str; 7] = [
    "AdminConfigToggle:",
    "AdminConfigVolume:",
    "AdminConfigVolumeCustom:",
    "AdminConfigTime:",
    "DeleteServiceAdmin:",
    "DeleteServiceAdmin_confirm:",
    "BackToServiceListAdmin:",
];

fn is_service_user_action(data: &str) -> bool {
    SERVICE_GUARD_PREFIXES
        .iter()
        .any(|prefix| data.starts_with(prefix))
        || TAMDID_FLOW_PREFIXES.iter().any(|prefix| data.starts_with(prefix))
}

fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit())
}

pub fn extract_service_code(data: &str) -> Option<String> {
    const DIRECT: [&str; 15] = [
        "othersSubLinks:",
        "showClients:",
        "get_single_links:",
        "get_xhttp_links:",
        "showSubLink:",
        "NextSubLinks:",
        "PrevSubLinks:",
        "UsageChart:",
        "UsageChartDay:",
        "TransferConfig:",
        "DeleteService:",
        "ConfirmDelete:",
        "getQrcode:",
        "KharidSize:",
        "KharidZaman:",
    ];
    for prefix in DIRECT {
        if data.starts_with(prefix) {
            let parts: Vec<&str> = data.split(':').collect();
            if parts.len() >= 2 && is_digits(parts[1]) {
                return Some(parts[1].to_string());
            }
        }
    }
    if let Some(rest) = data.strip_prefix("TamdidVPN_")
        && !rest.is_empty()
    {
        return Some(rest.to_string());
    }
    for prefix in ["ChangeLink:", "ChangeSub:"] {
        if let Some(rest) = data.strip_prefix(prefix)
            && let Some((_, code)) = rest.split_once(':')
            && !code.is_empty()
        {
            return Some(code.to_string());
        }
    }
    if data.starts_with("upgSize@") || data.starts_with("upgTime@") {
        return data.split('@').nth(1).map(str::to_string);
    }
    None
}

async fn resolve_service_for_callback(ctx: &Ctx, user_id: i64, data: &str) -> Option<Service> {
    if let Some(code) = extract_service_code(data) {
        return find_service(ctx, code.parse().ok()?).await;
    }
    let in_flow = TAMDID_FLOW_PREFIXES[1..]
        .iter()
        .any(|prefix| data.starts_with(prefix))
        || data.starts_with("upgSize@")
        || data.starts_with("upgTime@");
    if in_flow {
        let value = pgb_services::billing::user_state::get_data(ctx, user_id, "ConfigID").await;
        let code = super::helpers::value_text(&value)?;
        return find_service(ctx, code.parse().ok()?).await;
    }
    if data.starts_with("ConfirmDelete:") {
        let code = data.split(':').nth(1)?;
        return find_service(ctx, code.parse().ok()?).await;
    }
    None
}

async fn panel_user_status(panel: &Panels, service: &Service) -> Option<String> {
    let client = panel_client(panel);
    let user_id = pgb_services::billing::panel_tools::require_panel_userid(service).ok()?;
    let user = client.get_user_by_id(user_id).await.ok()?;
    Some(user.status.as_str().to_string())
}

fn flag(settings: Option<&Settings>, key: &str) -> bool {
    settings.is_some_and(|settings| settings.flag(key))
}

fn user_service_button_allowed(
    data: &str,
    service: &Service,
    panel: &Panels,
    settings: Option<&Settings>,
    panel_status: Option<&str>,
) -> bool {
    let is_test = service.is_test == Some(true);
    let status = panel_status.unwrap_or("").to_lowercase();
    let enabled = |attr: &str| panel_button_enabled(panel, attr);

    if data.starts_with("ChangeLink:") {
        return flag(settings, "change_link_mode") && enabled("btn_change_link");
    }
    if data.starts_with("ChangeSub:") {
        return flag(settings, "sub_mode") && enabled("btn_change_sub");
    }
    if data.starts_with("KharidSize:") || data.starts_with("upgSize@") {
        return !is_test
            && flag(settings, "upg_mode")
            && enabled("btn_hajm")
            && panel_has_volume_plans(panel);
    }
    if data.starts_with("KharidZaman:") || data.starts_with("upgTime@") {
        return !is_test
            && flag(settings, "extension_mode")
            && enabled("btn_zaman")
            && panel_has_time_plans(panel);
    }
    if [
        "showSubLink:",
        "NextSubLinks:",
        "PrevSubLinks:",
        "get_single_links:",
        "get_xhttp_links:",
    ]
    .iter()
    .any(|prefix| data.starts_with(prefix))
    {
        return flag(settings, "other_links_mode") && enabled("btn_other_links");
    }
    if data.starts_with("UsageChartDay:") {
        return flag(settings, "usage_chart_mode") && enabled("btn_usage_chart");
    }
    if data.starts_with("TamdidVPN_")
        || TAMDID_FLOW_PREFIXES[1..]
            .iter()
            .any(|prefix| data.starts_with(prefix))
    {
        return !is_test && flag(settings, "tamdid_mode") && enabled("btn_tamdid");
    }
    if data.starts_with("getQrcode:") {
        return flag(settings, "qr_mode") && enabled("btn_qr");
    }
    if data.starts_with("ConfirmDelete:") {
        return flag(settings, "del_service_mode")
            && enabled("btn_del_service")
            && matches!(status.as_str(), "disabled" | "expired" | "limited");
    }
    if data.starts_with("TransferConfig:") {
        return flag(settings, "transfer_config_mode") && enabled("btn_transfer");
    }
    if data.starts_with("othersSubLinks:") {
        return flag(settings, "other_links_mode") && enabled("btn_other_links");
    }
    if data.starts_with("showClients:") {
        return flag(settings, "client_list_mode") && enabled("btn_clients");
    }
    if data.starts_with("UsageChart:") {
        return flag(settings, "usage_chart_mode") && enabled("btn_usage_chart");
    }
    if data.starts_with("DeleteService:") {
        return flag(settings, "del_service_mode")
            && enabled("btn_del_service")
            && matches!(status.as_str(), "disabled" | "expired" | "limited");
    }
    false
}

async fn is_fair_usage_volume_blocked(ctx: &Ctx, service: &Service) -> bool {
    if service.package_size.unwrap_or(0) == 0 {
        return false;
    }
    let Some(panel_code) = service.in_panel else {
        return false;
    };
    if find_panel(ctx, panel_code).await.is_none() {
        return false;
    }
    is_fair_usage_service(ctx, service).await
}

pub async fn guard_admin_only_service_callback(event: &CallbackEvent, data: &str) -> anyhow::Result<bool> {
    let admin_only = data.starts_with("service_info_admin:")
        || ADMIN_ONLY_PREFIXES.iter().any(|prefix| data.starts_with(prefix));
    if admin_only && !event.bot().is_admin(event.sender_id()) {
        alert(event, static_text("services.admin_only")).await?;
        return Ok(false);
    }
    Ok(true)
}

/// Checks ownership and per-button availability for service callbacks; returns false when blocked.
pub async fn guard_user_service_callback(
    ctx: &Ctx,
    event: &CallbackEvent,
    data: &str,
) -> anyhow::Result<bool> {
    let sender = event.sender_id();
    if event.bot().is_admin(sender) {
        return Ok(true);
    }
    if !is_service_user_action(data) {
        return Ok(true);
    }

    let Some(service) = resolve_service_for_callback(ctx, sender, data).await else {
        alert(event, static_text("services.not_yours")).await?;
        return Ok(false);
    };
    if !is_owner(&service, sender) {
        alert(event, static_text("services.not_yours")).await?;
        return Ok(false);
    }

    let Some(panel_code) = service.in_panel else {
        alert(event, static_text("services.panel_missing")).await?;
        return Ok(false);
    };
    let Some(panel) = find_panel(ctx, panel_code).await else {
        alert(event, static_text("services.panel_missing")).await?;
        return Ok(false);
    };

    let settings = find_settings(ctx).await;
    let panel_status = if data.starts_with("DeleteService:") || data.starts_with("ConfirmDelete:") {
        panel_user_status(&panel, &service).await
    } else {
        None
    };

    if !user_service_button_allowed(
        data,
        &service,
        &panel,
        settings.as_deref(),
        panel_status.as_deref(),
    ) {
        alert(event, static_text("services.option_disabled")).await?;
        return Ok(false);
    }

    if (data.starts_with("KharidSize:") || data.starts_with("upgSize@"))
        && is_fair_usage_volume_blocked(ctx, &service).await
    {
        alert(event, static_text("services.no_extra_volume")).await?;
        return Ok(false);
    }
    Ok(true)
}

pub async fn run_service_callback_guards(
    ctx: &Ctx,
    event: &CallbackEvent,
    data: &str,
) -> anyhow::Result<bool> {
    if !guard_admin_only_service_callback(event, data).await? {
        return Ok(false);
    }
    guard_user_service_callback(ctx, event, data).await
}
