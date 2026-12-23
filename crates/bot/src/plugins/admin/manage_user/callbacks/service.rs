use crate::shared::utils::pytext::percent_encode;
use chrono::{TimeDelta, Utc};
use pgb_core::i18n::tr;
use pgb_domain::db::SqlValue;
use pgb_domain::format::dates::{DateInput, timestamp_to_persian_expiry};
use pgb_domain::format::traffic::{PyNum, format_size};
use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::services;
use pgb_domain::texts::{default_bot_text, get_bot_text};
use pgb_panel::PanelError;
use pgb_panel::models::{UserModify, UserStatus};
use pgb_services::billing::panel_tools::{panel_client, require_panel_userid};
use pgb_services::billing::user_state::{set_data, set_step};
use pgb_services::payments::support::log_type;
use pgb_services::webapp::usernames::username_lookup_failed_message;
use pgb_services::{Ctx, LogText};

use crate::framework::{CallbackEvent, EventCommon, HandlerResult};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::keyboards::services::{ServiceButtonsOptions, create_inline_service_buttons};
use crate::plugins::user::services::helpers::{
    build_service_info_message_text, date_stamps, edit_service_view, find_panel, find_service, find_settings,
};
use crate::shared::utils::username::generate_unique_username;

use super::super::service::{admin_service_list_data, data_int, finalize_admin_config, py_int};
use super::super::states::{
    MANAGE_USER_SERVICE_CALLBACK_PREFIXES, STEP_ADMIN_CONFIG_TIME_INPUT, STEP_ADMIN_CONFIG_VOLUME_INPUT,
    STEP_ADMIN_ENTER_USERNAME, STEP_CREATE_CONFIG_GB,
};

const QR_API_PREFIX: &str = "https://api.qrserver.com/v1/create-qr-code/?size=450x450&data=";

pub fn is_manage_user_service_callback(data: &str) -> bool {
    data == "admin_random_username"
        || MANAGE_USER_SERVICE_CALLBACK_PREFIXES
            .iter()
            .any(|prefix| data.starts_with(prefix))
}

async fn alert(event: &CallbackEvent, text: impl Into<String>) -> HandlerResult {
    event.answer_alert(text).await?;
    Ok(())
}

fn panel_status(err: &anyhow::Error) -> Option<u16> {
    err.downcast_ref::<PanelError>().and_then(PanelError::status)
}

fn bytes(value: i64) -> String {
    format_size(Some(PyNum::Int(value)), 0)
}

fn back_to(code: &str) -> InlineRows {
    vec![vec![InlineButton::inline(
        tr("common.back", &[]),
        format!("service_info_admin:{code}"),
    )]]
}

fn second(data: &str) -> String {
    data.split(':').nth(1).unwrap_or_default().to_string()
}

async fn service_and_panel(ctx: &Ctx, code: &str) -> (Option<Service>, Option<Panels>) {
    let Some(service) = find_service(ctx, services::py_int_str(code).unwrap_or(-1)).await else {
        return (None, None);
    };
    let panel = find_panel(ctx, service.in_panel.unwrap_or_default()).await;
    (Some(service), panel)
}

fn delete_log(service: &Service, reason: &str) -> LogText {
    let (mf, jf) = date_stamps();
    LogText::t(
        "admin_logs.service_deleted",
        &[
            (
                "user_id",
                &service.id.map_or_else(|| "None".to_string(), |id| id.to_string()),
            ),
            ("username", &service.username),
            ("mf", &mf),
            ("jf", &jf),
            ("reason", &reason),
        ],
    )
}

async fn delete_service_confirm(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let parts: Vec<&str> = data.split(':').collect();
    if parts.len() != 3 {
        return alert(event, "Invalid data.").await;
    }
    let mode = parts[2];
    let service_code = py_int(parts[1])?;
    let Some(service) = find_service(ctx, service_code).await else {
        return alert(event, "Service not found.").await;
    };
    let owner = service.id.map_or_else(|| "None".to_string(), |id| id.to_string());
    let back = vec![InlineButton::inline(
        tr("common.back_plain", &[]),
        admin_service_list_data(&owner),
    )];
    let panel = find_panel(ctx, service.in_panel.unwrap_or_default()).await;
    let outcome = async {
        let mut log_reason = "";
        if matches!(mode, "panel" | "both")
            && let Some(panel) = &panel
        {
            panel_client(panel)
                .remove_user_by_id(require_panel_userid(&service)?)
                .await?;
            log_reason = if mode == "panel" {
                "panel only"
            } else {
                "panel and DB"
            };
        } else if mode == "panel" && panel.is_none() {
            event
                .edit(tr("manage_user.delete_panel_missing", &[]))
                .buttons(back.clone())
                .await?;
            return anyhow::Ok(());
        }
        if matches!(mode, "db" | "both") {
            services::delete_service(&ctx.app.db, service_code).await;
            log_reason = if mode == "db" { "DB only" } else { "panel and DB" };
        }
        let message = match mode {
            "db" => tr("manage_user.deleted_from_db", &[]),
            "panel" => tr("manage_user.deleted_from_panel", &[]),
            "both" => tr("manage_user.deleted_from_both", &[]),
            _ => tr("manage_user.done", &[]),
        };
        ctx.enqueue_log_markdown(log_type::OTHER, delete_log(&service, log_reason))
            .await;
        event.edit(message).buttons(back.clone()).await?;
        Ok(())
    }
    .await;
    let Err(err) = outcome else {
        return Ok(());
    };
    match panel_status(&err) {
        Some(404) if matches!(mode, "panel" | "both") => {
            if mode == "both" {
                services::delete_service(&ctx.app.db, service_code).await;
            }
            let text = if mode == "both" {
                tr("manage_user.not_on_panel_db_deleted", &[])
            } else {
                tr("manage_user.not_on_panel", &[])
            };
            event.edit(text).buttons(back).await?;
            ctx.enqueue_log_markdown(
                log_type::OTHER,
                delete_log(&service, "user not on panel; DB delete applied."),
            )
            .await;
        }
        Some(_) => {
            tracing::error!("HTTP error on delete: {err:#}");
            event.edit(tr("manage_user.try_again", &[])).await?;
        }
        None => {
            tracing::error!("Delete error: {err:#}");
            event.edit(tr("manage_user.try_again", &[])).await?;
        }
    }
    Ok(())
}

async fn service_info_admin(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let code = second(data);
    let Some(service) = find_service(ctx, services::py_int_str(&code).unwrap_or(-1)).await else {
        return alert(event, tr("services.service_missing", &[])).await;
    };
    let owner = service.id.map_or_else(|| "None".to_string(), |id| id.to_string());
    let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        event
            .edit(tr("manage_user.panel_missing_delete", &[]))
            .buttons(vec![
                InlineButton::inline(tr("common.back", &[]), admin_service_list_data(&owner)),
                InlineButton::inline(
                    tr("manage_user.delete_service_red_button", &[]),
                    format!("DeleteServiceAdmin:{code}"),
                ),
            ])
            .await?;
        return Ok(());
    };
    let outcome = async {
        let user = panel_client(&panel)
            .get_user_by_id(require_panel_userid(&service)?)
            .await?;
        let (text, primary_subscription_url) =
            build_service_info_message_text(ctx, &service, &panel, &user).await;
        set_step(
            ctx,
            event.sender_id(),
            &format!("ToServiceAdmin:{}", service.code),
        )
        .await;
        let settings = find_settings(ctx).await;
        let rows = create_inline_service_buttons(
            ctx,
            &service,
            &panel,
            settings.as_deref(),
            ServiceButtonsOptions {
                admin: true,
                link: Some(&primary_subscription_url),
                status: Some(user.status.as_str()),
            },
        )
        .await?;
        let qr_url = format!("{QR_API_PREFIX}{}", percent_encode(&primary_subscription_url));
        edit_service_view(ctx, event, &text, rows, Some(&qr_url)).await
    }
    .await;
    let Err(err) = outcome else {
        return Ok(());
    };
    match panel_status(&err) {
        Some(404) => {
            let rows = vec![
                vec![InlineButton::inline(
                    tr("manage_user.delete_service_button", &[]),
                    format!("DeleteServiceAdmin:{}", service.code),
                )],
                vec![InlineButton::inline(
                    tr("manage_user.back_to_services_button", &[]),
                    admin_service_list_data(&owner),
                )],
            ];
            edit_service_view(ctx, event, &tr("services.user_missing", &[]), rows, None).await?;
            tracing::error!("admin service info: panel user not found code={}", service.code);
        }
        Some(status) => {
            event.edit(tr("services.user_failed", &[])).await?;
            let body = err
                .downcast_ref::<PanelError>()
                .and_then(PanelError::body)
                .unwrap_or_default()
                .to_string();
            tracing::error!("admin service info fetch failed: {status} - {body}");
        }
        None => {
            event.edit(tr("manage_user.unexpected_error", &[])).await?;
            tracing::error!("admin service info unexpected error: {err:#}");
        }
    }
    Ok(())
}

async fn toggle_config(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let code = second(data);
    let (service, panel) = service_and_panel(ctx, &code).await;
    let Some(service) = service else {
        return alert(event, tr("manage_user.service_not_found", &[])).await;
    };
    let Some(panel) = panel else {
        return alert(event, tr("manage_user.panel_not_found", &[])).await;
    };
    let outcome = async {
        let client = panel_client(&panel);
        let panel_userid = require_panel_userid(&service)?;
        let user = client.get_user_by_id(panel_userid).await?;
        let disable = user.status.as_str().to_lowercase() == "active";
        let new_status = if disable {
            UserStatus::Disabled
        } else {
            UserStatus::Active
        };
        client
            .modify_user_by_id(
                panel_userid,
                &UserModify {
                    status: Some(new_status),
                    ..UserModify::default()
                },
            )
            .await?;
        anyhow::Ok(disable)
    }
    .await;
    match outcome {
        Ok(disabled) => {
            let label = if disabled {
                tr("common.inactive", &[])
            } else {
                tr("common.active", &[])
            };
            alert(event, tr("manage_user.status_changed", &[("label", &label)])).await?;
        }
        Err(err) => {
            tracing::error!("AdminConfigToggle: {err:#}");
            alert(event, tr("manage_user.status_change_failed", &[])).await?;
        }
    }
    event
        .edit_markup()
        .buttons(vec![vec![InlineButton::inline(
            tr("admin_stats.refresh_button", &[]),
            format!("service_info_admin:{code}"),
        )]])
        .await?;
    Ok(())
}

fn volume_menu(code: &str) -> InlineRows {
    let op =
        |label: &str, value: &str| InlineButton::inline(label, format!("AdminConfigVolume:{code}:{value}"));
    vec![
        vec![op("➕ 100 MB", "+0.1"), op("➕ 500 MB", "+0.5")],
        vec![op("➕ 1 GB", "+1"), op("➕ 5 GB", "+5")],
        vec![op("➖ 100 MB", "-0.1"), op("➖ 500 MB", "-0.5")],
        vec![op("➖ 1 GB", "-1"), op("➖ 5 GB", "-5")],
        vec![InlineButton::inline(
            tr("manage_user.custom_volume_button", &[]),
            format!("AdminConfigVolumeCustom:{code}"),
        )],
        back_to(code).remove(0),
    ]
}

async fn change_volume(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let parts: Vec<&str> = data.split(':').collect();
    if parts.len() == 2 {
        event
            .edit(tr("manage_user.volume_options", &[]))
            .buttons(volume_menu(parts[1]))
            .await?;
        return Ok(());
    }
    if parts.len() != 3 {
        return Ok(());
    }
    let (code, op) = (parts[1], parts[2]);
    let mut chars = op.chars();
    let sign = chars
        .next()
        .ok_or_else(|| anyhow::anyhow!("string index out of range"))?;
    let rest = chars.as_str();
    let gb: f64 = if rest.is_empty() { "0" } else { rest }
        .trim()
        .parse()
        .unwrap_or(0.0);
    let (service, panel) = service_and_panel(ctx, code).await;
    let Some(service) = service else {
        return alert(event, tr("manage_user.service_not_found", &[])).await;
    };
    let Some(panel) = panel else {
        return alert(event, tr("manage_user.panel_not_found", &[])).await;
    };
    let outcome = async {
        let client = panel_client(&panel);
        let panel_userid = require_panel_userid(&service)?;
        let user = client.get_user_by_id(panel_userid).await?;
        let current = user.data_limit.unwrap_or(0);
        let used = user.used_traffic;
        let delta = (gb * 1024f64.powi(3)) as i64 * if sign == '+' { 1 } else { -1 };
        let new_limit = used.max(current + delta);
        if sign == '-' && new_limit == current {
            alert(
                event,
                tr(
                    "manage_user.volume_decrease_refused",
                    &[("used", &bytes(used)), ("max", &bytes(current - used))],
                ),
            )
            .await?;
            return anyhow::Ok(());
        }
        client
            .modify_user_by_id(
                panel_userid,
                &UserModify {
                    data_limit: Some(new_limit),
                    ..UserModify::default()
                },
            )
            .await?;
        services::update_service(
            &ctx.app.db,
            code,
            vec![("package_size", SqlValue::from(new_limit))],
        )
        .await;
        event
            .edit(tr("manage_user.volume_changed", &[("volume", &bytes(new_limit))]))
            .buttons(back_to(code))
            .await?;
        Ok(())
    }
    .await;
    if let Err(err) = outcome {
        tracing::error!("AdminConfigVolume: {err:#}");
        alert(event, tr("manage_user.volume_change_failed", &[])).await?;
    }
    Ok(())
}

fn time_menu(code: &str) -> InlineRows {
    let op =
        |label: &str, value: &str| InlineButton::inline(label, format!("AdminConfigTime:{code}:{value}"));
    vec![
        vec![
            op(&tr("manage_user.plus_1_day", &[]), "+1"),
            op(&tr("manage_user.plus_7_days", &[]), "+7"),
        ],
        vec![
            op(&tr("manage_user.minus_1_day", &[]), "-1"),
            op(&tr("manage_user.minus_7_days", &[]), "-7"),
        ],
        vec![InlineButton::inline(
            tr("manage_user.custom_days_button", &[]),
            format!("AdminConfigTimeCustom:{code}"),
        )],
        back_to(code).remove(0),
    ]
}

async fn change_time(ctx: &Ctx, event: &CallbackEvent, data: &str) -> HandlerResult {
    let parts: Vec<&str> = data.split(':').collect();
    if parts.len() == 2 {
        event
            .edit(tr("manage_user.time_options", &[]))
            .buttons(time_menu(parts[1]))
            .await?;
        return Ok(());
    }
    if parts.len() != 3 {
        return Ok(());
    }
    let (code, op) = (parts[1], parts[2]);
    let mut chars = op.chars();
    let sign = chars
        .next()
        .ok_or_else(|| anyhow::anyhow!("string index out of range"))?;
    let rest = chars.as_str();
    let days = py_int(if rest.is_empty() { "0" } else { rest })?;
    let (service, panel) = service_and_panel(ctx, code).await;
    let Some(service) = service else {
        return alert(event, tr("manage_user.service_not_found", &[])).await;
    };
    let Some(panel) = panel else {
        return alert(event, tr("manage_user.panel_not_found", &[])).await;
    };
    let outcome = async {
        let now = Utc::now();
        let client = panel_client(&panel);
        let panel_userid = require_panel_userid(&service)?;
        let user = client.get_user_by_id(panel_userid).await?;
        let expire = match user.expire.as_ref().map(|value| value.timestamp()) {
            Some(ts) if ts != 0 => chrono::DateTime::from_timestamp(ts, 0).unwrap_or(now),
            _ => now,
        };
        let delta = days * if sign == '+' { 1 } else { -1 };
        let new_expire = if sign == '-' {
            let remaining_days = (expire - now).num_seconds().div_euclid(86_400);
            if remaining_days <= 0 {
                alert(event, tr("manage_user.time_decrease_refused", &[])).await?;
                return anyhow::Ok(());
            }
            let candidate = expire - TimeDelta::days(days.min(remaining_days));
            if candidate <= now {
                now + TimeDelta::days(1)
            } else {
                candidate
            }
        } else {
            let candidate = expire + TimeDelta::days(delta);
            if candidate <= now {
                now + TimeDelta::days(1)
            } else {
                candidate
            }
        };
        let new_ts = new_expire.timestamp();
        client
            .modify_user_by_id(
                panel_userid,
                &UserModify {
                    expire: Some(new_ts.into()),
                    ..UserModify::default()
                },
            )
            .await?;
        services::update_service(
            &ctx.app.db,
            code,
            vec![("expiration_time", SqlValue::from(new_ts))],
        )
        .await;
        let expiry = timestamp_to_persian_expiry(DateInput::Timestamp(
            new_expire.timestamp_micros() as f64 / 1_000_000.0,
        ))?;
        event
            .edit(tr("manage_user.expiry_changed", &[("expiry", &expiry)]))
            .buttons(back_to(code))
            .await?;
        Ok(())
    }
    .await;
    if let Err(err) = outcome {
        tracing::error!("AdminConfigTime: {err:#}");
        alert(event, tr("manage_user.time_change_failed", &[])).await?;
    }
    Ok(())
}

async fn random_username(ctx: &Ctx, event: &CallbackEvent) -> HandlerResult {
    let panel = match data_int(ctx, event.sender_id(), "AdminPanel").await {
        Some(code) => find_panel(ctx, code).await,
        None => None,
    };
    let Some(panel) = panel else {
        anyhow::bail!("admin random username: panel not found");
    };
    let username = match generate_unique_username(&panel).await {
        Ok(username) => username,
        Err(_) => return alert(event, username_lookup_failed_message()).await,
    };
    finalize_admin_config(&event.to_any(), &username).await
}

pub async fn handle_manage_user_service_callbacks(event: &CallbackEvent, data: &str) -> HandlerResult {
    let ctx = event.ctx();
    let sender = event.sender_id();
    if data.starts_with("DeleteServiceAdmin:") {
        let parts: Vec<&str> = data.split(':').collect();
        if parts.len() < 2 {
            return alert(event, "Invalid data.").await;
        }
        let service_code = py_int(parts[1])?;
        if find_service(ctx, service_code).await.is_none() {
            return alert(event, "Service not found.").await;
        }
        event
            .edit(tr("manage_user.delete_mode_prompt", &[]))
            .buttons(vec![
                vec![
                    InlineButton::inline(
                        tr("manage_user.delete_db_only_button", &[]),
                        format!("DeleteServiceAdmin_confirm:{service_code}:db"),
                    ),
                    InlineButton::inline(
                        tr("manage_user.delete_panel_only_button", &[]),
                        format!("DeleteServiceAdmin_confirm:{service_code}:panel"),
                    ),
                ],
                vec![InlineButton::inline(
                    tr("manage_user.delete_both_places_button", &[]),
                    format!("DeleteServiceAdmin_confirm:{service_code}:both"),
                )],
                vec![InlineButton::inline(
                    tr("common.back_plain", &[]),
                    format!("service_info_admin:{service_code}"),
                )],
            ])
            .await?;
    } else if data.starts_with("DeleteServiceAdmin_confirm:") {
        delete_service_confirm(ctx, event, data).await?;
    } else if data.starts_with("service_info_admin:") {
        service_info_admin(ctx, event, data).await?;
    } else if data.starts_with("AdminConfigToggle:") {
        toggle_config(ctx, event, data).await?;
    } else if data.starts_with("AdminConfigVolumeCustom:") {
        let code = second(data);
        set_data(ctx, sender, "AdminConfigVolumeInputCode", code.clone()).await;
        set_step(ctx, sender, STEP_ADMIN_CONFIG_VOLUME_INPUT).await;
        event
            .edit(tr("manage_user.custom_volume_prompt", &[]))
            .buttons(back_to(&code))
            .await?;
    } else if data.starts_with("AdminConfigVolume:") {
        change_volume(ctx, event, data).await?;
    } else if data.starts_with("AdminConfigTimeCustom:") {
        let code = second(data);
        set_data(ctx, sender, "AdminConfigTimeInputCode", code.clone()).await;
        set_step(ctx, sender, STEP_ADMIN_CONFIG_TIME_INPUT).await;
        event
            .edit(tr("manage_user.custom_days_prompt", &[]))
            .buttons(back_to(&code))
            .await?;
    } else if data.starts_with("AdminConfigTime:") {
        change_time(ctx, event, data).await?;
    } else if data.starts_with("CreateConfigFor:") {
        event.edit(tr("manage_user.config_volume_prompt", &[])).await?;
        set_step(ctx, sender, STEP_CREATE_CONFIG_GB).await;
        set_data(ctx, sender, "UserID", py_int(&second(data))?).await;
    } else if data.starts_with("MakeConfig:") {
        let default = default_bot_text(&ctx.app.i18n, "enter_username_message", None).unwrap_or_default();
        let username_message = get_bot_text(&ctx.app.db, "enter_username_message", &default, None).await;
        event
            .edit(username_message)
            .buttons(vec![InlineButton::inline(
                tr("manage_user.default_username_button", &[]),
                "admin_random_username",
            )])
            .await?;
        set_data(ctx, sender, "AdminPanel", py_int(&second(data))?).await;
        set_step(ctx, sender, STEP_ADMIN_ENTER_USERNAME).await;
    } else if data == "admin_random_username" {
        random_username(ctx, event).await?;
    }
    Ok(())
}
