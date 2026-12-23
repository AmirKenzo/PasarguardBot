use chrono::{TimeDelta, Utc};
use pgb_core::i18n::{is_text, tr};
use pgb_domain::db::SqlValue;
use pgb_domain::format::conversions::{gigabytes_to_bytes, normalise_phone_number};
use pgb_domain::format::dates::{DateInput, timestamp_to_persian_expiry};
use pgb_domain::format::traffic::{PyNum, format_size};
use pgb_domain::models::Service;
use pgb_domain::repo::{panels as panels_repo, reseller_accounts, services, user as user_repo};
use pgb_panel::models::UserModify;
use pgb_services::Ctx;
use pgb_services::billing::panel_tools::{panel_client, require_panel_userid};
use pgb_services::billing::user_state::{delete_data, get_step, set_data, set_step};
use pgb_services::reseller::admin_tools::{
    extend_account_by_admin, set_data_limit_by_admin, set_max_users_by_admin, set_reseller_usage_cap_by_admin,
};
use pgb_services::users::admin_profile::build_manage_user_menu_text;
use pgb_telegram::ParseMode;
use serde_json::{Value, json};

use super::texts::manage_user_id_prompt;
use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation};
use crate::keyboards::admin::{build_admin_reseller_account_buttons, create_inline_manageuser, panel_back};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::plugins::PluginContext;
use crate::plugins::user::reseller::callbacks::parse_usage_cap_gb;
use crate::plugins::user::reseller::helpers::build_reseller_account_detail_text;
use crate::plugins::user::services::helpers::{build_service_text, find_panel, find_service, find_user};
use crate::shared::reseller_plan_guides::parse_number;
use crate::shared::utils::username::is_valid_username;

use super::service::{data_text, finalize_admin_config, py_int, py_isdigit, random_username_button};
use super::states::*;

fn has_text(msg: &str) -> bool {
    !msg.trim().is_empty()
}

fn back_to_config(code: &str) -> InlineRows {
    vec![vec![InlineButton::inline(
        tr("manage_user.back_to_config", &[]),
        format!("service_info_admin:{code}"),
    )]]
}

fn bytes(value: i64) -> String {
    format_size(Some(PyNum::Int(value)), 0)
}

async fn clear_reseller_tool(ctx: &Ctx, admin_id: i64) {
    delete_data(ctx, admin_id, RESELLER_TOOL_USER_KEY).await;
    delete_data(ctx, admin_id, RESELLER_TOOL_CODE_KEY).await;
    delete_data(ctx, admin_id, RESELLER_TOOL_KIND_KEY).await;
    set_step(ctx, admin_id, STEP_MTO_USER_INFO).await;
}

async fn respond_reseller_detail(event: &MessageEvent, user_id: i64, code: i64) -> HandlerResult {
    let ctx = event.ctx();
    if let Ok(account) = reseller_accounts::get_account(&ctx.app.db, code).await {
        let text = build_reseller_account_detail_text(ctx, &account, false).await;
        event
            .respond(text)
            .buttons(build_admin_reseller_account_buttons(user_id, &account))
            .parse_mode(ParseMode::Markdown)
            .await?;
    }
    Ok(())
}

async fn process_reseller_tool_input(event: &MessageEvent, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let admin_id = event.sender_id();
    let user_id_raw = data_text(ctx, admin_id, RESELLER_TOOL_USER_KEY).await;
    let code_raw = data_text(ctx, admin_id, RESELLER_TOOL_CODE_KEY).await;
    let kind = data_text(ctx, admin_id, RESELLER_TOOL_KIND_KEY)
        .await
        .unwrap_or_default();
    let (Some(user_id_raw), Some(code_raw)) = (user_id_raw, code_raw) else {
        clear_reseller_tool(ctx, admin_id).await;
        event.respond(tr("manage_user.session_expired", &[])).await?;
        return Ok(());
    };
    if !RESELLER_TOOL_KINDS.contains(&kind.as_str()) {
        clear_reseller_tool(ctx, admin_id).await;
        event.respond(tr("manage_user.session_expired", &[])).await?;
        return Ok(());
    }
    let target_user_id = py_int(&user_id_raw)?;
    let code = py_int(&code_raw)?;
    let account = match reseller_accounts::get_account(&ctx.app.db, code).await {
        Ok(account) if account.telegram_id == target_user_id => account,
        _ => {
            clear_reseller_tool(ctx, admin_id).await;
            event.respond(tr("reseller.account_not_found", &[])).await?;
            return Ok(());
        }
    };

    let value = match parse_number(Some(msg), kind == "maxusers", !kind.starts_with("volume")) {
        Ok(value) => value,
        Err(error) => {
            event
                .respond(tr("manage_user.invalid_input", &[("error", &error)]))
                .await?;
            return Ok(());
        }
    };
    let (success, result_msg) = match kind.as_str() {
        "volume_set" => set_data_limit_by_admin(ctx, &account, Some(value.as_f64()), None, admin_id).await?,
        "volume_add" => set_data_limit_by_admin(ctx, &account, None, Some(value.as_f64()), admin_id).await?,
        "days" => extend_account_by_admin(ctx, &account, value.as_i64(), admin_id).await?,
        _ => set_max_users_by_admin(ctx, &account, value.as_i64(), admin_id).await?,
    };
    clear_reseller_tool(ctx, admin_id).await;
    let prefix = if success { "✅ " } else { "❌ " };
    event.respond(format!("{prefix}{result_msg}")).await?;
    respond_reseller_detail(event, target_user_id, code).await
}

async fn clear_usage_cap(ctx: &Ctx, admin_id: i64) {
    delete_data(ctx, admin_id, USAGE_CAP_USER_KEY).await;
    delete_data(ctx, admin_id, USAGE_CAP_CODE_KEY).await;
    set_step(ctx, admin_id, STEP_MTO_USER_INFO).await;
}

async fn process_usage_cap_input(event: &MessageEvent, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let sender = event.sender_id();
    let user_id_raw = data_text(ctx, sender, USAGE_CAP_USER_KEY).await;
    let code_raw = data_text(ctx, sender, USAGE_CAP_CODE_KEY).await;
    let (Some(user_id_raw), Some(code_raw)) = (user_id_raw, code_raw) else {
        event.respond(tr("manage_user.session_expired", &[])).await?;
        set_step(ctx, sender, STEP_MTO_USER_INFO).await;
        return Ok(());
    };
    let Some(gb) = parse_usage_cap_gb(msg) else {
        event.respond(tr("reseller.cap_invalid", &[])).await?;
        return Ok(());
    };
    let code = py_int(&code_raw)?;
    let target_user_id = py_int(&user_id_raw)?;
    let account = match reseller_accounts::get_account(&ctx.app.db, code).await {
        Ok(account) if account.telegram_id == target_user_id => account,
        _ => {
            event.respond(tr("reseller.account_not_found", &[])).await?;
            clear_usage_cap(ctx, sender).await;
            return Ok(());
        }
    };
    if account.pricing_mode != "usage" {
        event.respond(tr("reseller.cap_usage_only", &[])).await?;
        clear_usage_cap(ctx, sender).await;
        return Ok(());
    }
    let gigabytes = (gb > 0.0).then_some(gb);
    let (success, result_msg) = set_reseller_usage_cap_by_admin(ctx, &account, gigabytes, sender).await?;
    clear_usage_cap(ctx, sender).await;
    event.respond(result_msg).await?;
    if success {
        respond_reseller_detail(event, target_user_id, code).await?;
    }
    Ok(())
}

fn parse_signed(text: &str) -> Result<i64, ()> {
    let s = text.trim();
    if let Some(rest) = s.strip_prefix('-') {
        let rest = if rest.is_empty() { "0" } else { rest };
        return services::py_int_str(rest.trim()).map(|v| -v).ok_or(());
    }
    if let Some(rest) = s.strip_prefix('+') {
        let rest = if rest.is_empty() { "0" } else { rest };
        return services::py_int_str(rest.trim()).ok_or(());
    }
    services::py_int_str(if s.is_empty() { "0" } else { s }).ok_or(())
}

async fn load_service_and_panel(
    event: &MessageEvent,
    code_str: &str,
    code_key: &str,
) -> anyhow::Result<Option<(Service, pgb_domain::models::Panels)>> {
    let ctx = event.ctx();
    let sender = event.sender_id();
    let Some(service) = find_service(ctx, py_int(code_str)?).await else {
        event.respond(tr("manage_user.service_not_found", &[])).await?;
        delete_data(ctx, sender, code_key).await;
        set_step(ctx, sender, STEP_MTO_USER_INFO).await;
        return Ok(None);
    };
    let Some(panel) = find_panel(ctx, service.in_panel.unwrap_or_default()).await else {
        event.respond(tr("manage_user.panel_not_found", &[])).await?;
        delete_data(ctx, sender, code_key).await;
        set_step(ctx, sender, STEP_MTO_USER_INFO).await;
        return Ok(None);
    };
    Ok(Some((service, panel)))
}

async fn process_volume_input(event: &MessageEvent, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let sender = event.sender_id();
    let Some(code_str) = data_text(ctx, sender, "AdminConfigVolumeInputCode").await else {
        event.respond("Session expired.").await?;
        set_step(ctx, sender, STEP_MTO_USER_INFO).await;
        return Ok(());
    };
    let s = msg.trim();
    let gb = match parse_signed(s) {
        Ok(gb) => gb,
        Err(()) if !s.starts_with(['-', '+']) => {
            event.respond(tr("manage_user.volume_invalid", &[])).await?;
            return Ok(());
        }
        Err(()) => anyhow::bail!("invalid literal for int(): {s:?}"),
    };
    if gb == 0 {
        event.respond(tr("manage_user.zero_not_allowed", &[])).await?;
        return Ok(());
    }
    let Some((service, panel)) =
        load_service_and_panel(event, &code_str, "AdminConfigVolumeInputCode").await?
    else {
        return Ok(());
    };
    let outcome = async {
        let client = panel_client(&panel);
        let user = client.get_user_by_id(require_panel_userid(&service)?).await?;
        let current = user.data_limit.unwrap_or(0);
        let used = user.used_traffic;
        let delta = gigabytes_to_bytes(gb.unsigned_abs() as f64) * if gb > 0 { 1 } else { -1 };
        let new_limit = used.max(current + delta);
        if gb < 0 && new_limit == current {
            event
                .respond(tr(
                    "manage_user.volume_decrease_refused",
                    &[("used", &bytes(used)), ("max", &bytes(current - used))],
                ))
                .await?;
            return anyhow::Ok(());
        }
        client
            .modify_user_by_id(
                require_panel_userid(&service)?,
                &UserModify {
                    data_limit: Some(new_limit),
                    ..UserModify::default()
                },
            )
            .await?;
        services::update_service(
            &ctx.app.db,
            py_int(&code_str)?,
            vec![("package_size", SqlValue::from(new_limit))],
        )
        .await;
        delete_data(ctx, sender, "AdminConfigVolumeInputCode").await;
        set_step(ctx, sender, STEP_MTO_USER_INFO).await;
        event
            .respond(tr("manage_user.volume_changed", &[("volume", &bytes(new_limit))]))
            .buttons(back_to_config(&code_str))
            .await?;
        Ok(())
    }
    .await;
    if let Err(err) = outcome {
        event.respond(tr("manage_user.error", &[("error", &err)])).await?;
    }
    Ok(())
}

async fn process_time_input(event: &MessageEvent, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let sender = event.sender_id();
    let Some(code_str) = data_text(ctx, sender, "AdminConfigTimeInputCode").await else {
        event.respond("Session expired.").await?;
        set_step(ctx, sender, STEP_MTO_USER_INFO).await;
        return Ok(());
    };
    let s = msg.trim();
    let days = match parse_signed(s) {
        Ok(days) => days,
        Err(()) if !s.starts_with(['-', '+']) => {
            event.respond(tr("manage_user.days_invalid", &[])).await?;
            return Ok(());
        }
        Err(()) => anyhow::bail!("invalid literal for int(): {s:?}"),
    };
    if days == 0 {
        event.respond(tr("manage_user.zero_not_allowed", &[])).await?;
        return Ok(());
    }
    let Some((service, panel)) = load_service_and_panel(event, &code_str, "AdminConfigTimeInputCode").await?
    else {
        return Ok(());
    };
    let outcome = async {
        let now = Utc::now();
        let client = panel_client(&panel);
        let user = client.get_user_by_id(require_panel_userid(&service)?).await?;
        let expire = match user.expire.as_ref().map(|value| value.timestamp()) {
            Some(ts) if ts != 0 => chrono::DateTime::from_timestamp(ts, 0).unwrap_or(now),
            _ => now,
        };
        let new_expire = if days < 0 {
            let remaining_days = (expire - now).num_seconds().div_euclid(86_400);
            if remaining_days <= 0 {
                event
                    .respond(tr("manage_user.time_decrease_refused", &[]))
                    .await?;
                return anyhow::Ok(());
            }
            let actual = days.unsigned_abs().min(remaining_days as u64) as i64;
            let candidate = expire - TimeDelta::days(actual);
            if candidate <= now {
                now + TimeDelta::days(1)
            } else {
                candidate
            }
        } else {
            let candidate = expire + TimeDelta::days(days);
            if candidate <= now {
                now + TimeDelta::days(1)
            } else {
                candidate
            }
        };
        let new_ts = new_expire.timestamp();
        client
            .modify_user_by_id(
                require_panel_userid(&service)?,
                &UserModify {
                    expire: Some(new_ts.into()),
                    ..UserModify::default()
                },
            )
            .await?;
        services::update_service(
            &ctx.app.db,
            py_int(&code_str)?,
            vec![("expiration_time", SqlValue::from(new_ts))],
        )
        .await;
        delete_data(ctx, sender, "AdminConfigTimeInputCode").await;
        set_step(ctx, sender, STEP_MTO_USER_INFO).await;
        let expiry = timestamp_to_persian_expiry(DateInput::Timestamp(
            new_expire.timestamp_micros() as f64 / 1_000_000.0,
        ))?;
        event
            .respond(tr("manage_user.expiry_changed", &[("expiry", &expiry)]))
            .buttons(back_to_config(&code_str))
            .await?;
        Ok(())
    }
    .await;
    if let Err(err) = outcome {
        event.respond(tr("manage_user.error", &[("error", &err)])).await?;
    }
    Ok(())
}

fn fmt_names(names: &[String]) -> String {
    const MAX_SHOW: usize = 30;
    if names.is_empty() {
        return "—".to_string();
    }
    let shown = names
        .iter()
        .take(MAX_SHOW)
        .cloned()
        .collect::<Vec<_>>()
        .join("`, `");
    let more = if names.len() > MAX_SHOW {
        format!(" (+{} more)", names.len() - MAX_SHOW)
    } else {
        String::new()
    };
    format!("`{shown}`{more}")
}

async fn process_bulk_delete(event: &MessageEvent, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let sender = event.sender_id();
    let Some(target_raw) = data_text(ctx, sender, "AdminBulkDeleteTargetUserId").await else {
        event.respond("Session expired. Use Back and try again.").await?;
        set_step(ctx, sender, STEP_MTO_USER_INFO).await;
        return Ok(());
    };
    let Some(target_user_id) = services::py_int_str(&target_raw) else {
        event.respond("Invalid session.").await?;
        delete_data(ctx, sender, "AdminBulkDeleteTargetUserId").await;
        set_step(ctx, sender, STEP_MTO_USER_INFO).await;
        return Ok(());
    };
    let requested: Vec<String> = msg
        .trim()
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    if requested.is_empty() {
        event.respond(tr("manage_user.list_empty", &[])).await?;
        return Ok(());
    }
    let requested_refs: Vec<&str> = requested.iter().map(String::as_str).collect();
    let mut services_list =
        services::get_services_by_user_and_usernames(db, target_user_id, &requested_refs).await;
    if services_list.is_empty() {
        services_list = services::get_services_by_usernames(db, &requested_refs)
            .await
            .into_iter()
            .filter(|service| service.id.is_none() || service.id == Some(target_user_id))
            .collect();
    }
    let mut name_to_service: Vec<(String, Service)> = Vec::new();
    for service in services_list {
        if service.username.is_empty() {
            continue;
        }
        let name = service.username.trim().to_string();
        match name_to_service.iter_mut().find(|(existing, _)| *existing == name) {
            Some(slot) => slot.1 = service,
            None => name_to_service.push((name, service)),
        }
    }
    let in_db: Vec<String> = name_to_service.iter().map(|(name, _)| name.clone()).collect();
    let not_in_db: Vec<String> = requested
        .iter()
        .filter(|name| !in_db.contains(name))
        .cloned()
        .collect();

    let mut entries = Vec::new();
    for (_, service) in &name_to_service {
        let mut on_panel = false;
        if let Some(panel_code) = service.in_panel
            && let Ok(Some(panel)) = panels_repo::get_panel_by_code(db, panel_code).await
            && let Some(panel_userid) = service.panel_userid.filter(|id| *id != 0)
        {
            on_panel = panel_client(&panel).get_user_by_id(panel_userid).await.is_ok();
        }
        entries.push(json!({
            "code": service.code,
            "username": service.username,
            "in_panel": service.in_panel,
            "on_panel": on_panel,
            "panel_userid": service.panel_userid,
        }));
    }
    let names_where = |flag: bool| -> Vec<String> {
        entries
            .iter()
            .filter(|entry| entry["on_panel"].as_bool() == Some(flag))
            .map(|entry| entry["username"].as_str().unwrap_or_default().to_string())
            .collect()
    };
    let on_panel_list = names_where(true);
    let not_on_panel_list = names_where(false);

    let report_text = tr(
        "manage_user.bulk_report",
        &[
            ("db_count", &in_db.len()),
            ("db_names", &fmt_names(&in_db)),
            ("on_panel_count", &on_panel_list.len()),
            ("on_panel_names", &fmt_names(&on_panel_list)),
            ("off_panel_count", &not_on_panel_list.len()),
            ("off_panel_names", &fmt_names(&not_on_panel_list)),
            ("missing_count", &not_in_db.len()),
            ("missing_names", &fmt_names(&not_in_db)),
        ],
    );
    let payload = json!({"target_user_id": target_user_id, "services": entries});
    set_data(
        ctx,
        sender,
        "AdminBulkDeleteData",
        Value::String(pgb_domain::pyfmt::json_dumps_unicode(&payload)),
    )
    .await;
    delete_data(ctx, sender, "AdminBulkDeleteTargetUserId").await;
    set_step(ctx, sender, STEP_MTO_USER_INFO).await;
    event
        .respond(report_text)
        .buttons(vec![
            vec![
                InlineButton::inline(tr("manage_user.delete_db_button", &[]), "BulkDeleteConfirm:db"),
                InlineButton::inline(
                    tr("manage_user.delete_panel_button", &[]),
                    "BulkDeleteConfirm:panel",
                ),
            ],
            vec![InlineButton::inline(
                tr("manage_user.delete_both_button", &[]),
                "BulkDeleteConfirm:both",
            )],
            vec![InlineButton::inline(
                tr("common.back_plain", &[]),
                format!("BackToUserManagement:{target_user_id}"),
            )],
        ])
        .await?;
    Ok(())
}

async fn process_search_config(event: &MessageEvent, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let sender = event.sender_id();
    let Some(target_raw) = data_text(ctx, sender, "AdminSearchConfigTargetUserId").await else {
        event.respond("Session expired. Use Back and try again.").await?;
        set_step(ctx, sender, STEP_MTO_USER_INFO).await;
        return Ok(());
    };
    let Some(target_user_id) = services::py_int_str(&target_raw) else {
        event.respond("Invalid session.").await?;
        delete_data(ctx, sender, "AdminSearchConfigTargetUserId").await;
        set_step(ctx, sender, STEP_MTO_USER_INFO).await;
        return Ok(());
    };
    let (found, total) =
        services::get_user_services_paginated(db, target_user_id, 1, 25, Some(msg.trim()), None).await;
    if found.is_empty() {
        event.respond(tr("manage_user.config_not_found", &[])).await?;
        return Ok(());
    }
    let display_user = match find_user(ctx, sender).await {
        Some(user) => Some(user),
        None => find_user(ctx, target_user_id).await,
    };
    let Some(display_user) = display_user else {
        event.respond("User not found.").await?;
        delete_data(ctx, sender, "AdminSearchConfigTargetUserId").await;
        set_step(ctx, sender, STEP_MTO_USER_INFO).await;
        return Ok(());
    };
    let mut rows: InlineRows = Vec::new();
    for service in &found {
        let panel_name = match service.in_panel {
            Some(code) => find_panel(ctx, code).await.map(|panel| panel.name),
            None => None,
        }
        .unwrap_or_else(|| "?".to_string());
        let text = build_service_text(service, &panel_name, &display_user);
        rows.push(vec![InlineButton::inline(
            text,
            format!("service_info_admin:{}", service.code),
        )]);
    }
    rows.push(vec![InlineButton::inline(
        tr("common.back_plain", &[]),
        format!("BackToUserManagement:{target_user_id}"),
    )]);
    event
        .respond(tr("manage_user.configs_found", &[("count", &total)]))
        .buttons(rows)
        .await?;
    delete_data(ctx, sender, "AdminSearchConfigTargetUserId").await;
    set_step(ctx, sender, STEP_MTO_USER_INFO).await;
    Ok(())
}

async fn process_confirm_phone(event: &MessageEvent, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let sender = event.sender_id();
    if ["🏠", "/start", "/panel"].contains(&msg) {
        delete_data(ctx, sender, "confirmPhoneUserId").await;
        set_step(ctx, sender, STEP_PANEL).await;
        event.respond(tr("manage_user.phone_canceled", &[])).await?;
        return Ok(());
    }
    let Some(target_raw) = data_text(ctx, sender, "confirmPhoneUserId").await else {
        event.respond(tr("manage_user.user_id_missing", &[])).await?;
        delete_data(ctx, sender, "confirmPhoneUserId").await;
        set_step(ctx, sender, STEP_PANEL).await;
        return Ok(());
    };
    let Some(target_user_id) = services::py_int_str(&target_raw) else {
        event.respond(tr("admin_support.invalid_user_id", &[])).await?;
        delete_data(ctx, sender, "confirmPhoneUserId").await;
        set_step(ctx, sender, STEP_PANEL).await;
        return Ok(());
    };
    let Some(phone_number) = normalise_phone_number(Some(msg)) else {
        event.respond(tr("manage_user.phone_invalid", &[])).await?;
        return Ok(());
    };
    let success = user_repo::update_user(
        &ctx.app.db,
        target_user_id,
        vec![("number", SqlValue::from(phone_number.clone()))],
    )
    .await
    .unwrap_or(false);
    if success {
        event
            .respond(tr(
                "manage_user.phone_updated",
                &[("user_id", &target_user_id), ("phone", &phone_number)],
            ))
            .await?;
    } else {
        event
            .respond(tr(
                "manage_user.phone_update_failed",
                &[("user_id", &target_user_id)],
            ))
            .await?;
    }
    delete_data(ctx, sender, "confirmPhoneUserId").await;
    set_step(ctx, sender, STEP_PANEL).await;
    Ok(())
}

async fn msg_manage_user_admin(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let sender = event.sender_id();
    let msg = event.text().to_string();
    let step = get_step(&ctx, sender).await.unwrap_or_default();

    match step.as_str() {
        STEP_PANEL if is_text("admin_menu.manage_user", &msg) => {
            event
                .respond(manage_user_id_prompt())
                .buttons(panel_back())
                .await?;
            set_step(&ctx, sender, STEP_MTO_USER).await;
        }
        STEP_ADMIN_RESELLER_TOOL if has_text(&msg) => {
            process_reseller_tool_input(&event, &msg).await?;
        }
        STEP_ADMIN_RESELLER_USAGE_CAP_INPUT if has_text(&msg) => {
            process_usage_cap_input(&event, &msg).await?;
        }
        STEP_ADMIN_CONFIG_VOLUME_INPUT if has_text(&msg) => {
            process_volume_input(&event, &msg).await?;
        }
        STEP_ADMIN_CONFIG_TIME_INPUT if has_text(&msg) => {
            process_time_input(&event, &msg).await?;
        }
        STEP_ADMIN_ENTER_USERNAME => {
            if has_text(&msg) {
                let username = msg.trim();
                if !is_valid_username(username) {
                    event
                        .respond(tr("shop.invalid_username", &[]))
                        .buttons(vec![random_username_button()])
                        .await?;
                } else {
                    finalize_admin_config(&event.to_any(), username).await?;
                }
            } else {
                event
                    .respond(tr("manage_user.username_text_only", &[]))
                    .buttons(vec![random_username_button()])
                    .await?;
            }
            return stop_propagation();
        }
        STEP_CREATE_CONFIG_GB if !msg.is_empty() => {
            if py_isdigit(&msg) {
                event.respond(tr("manage_user.days_prompt", &[])).await?;
                set_step(&ctx, sender, STEP_GB_CONFIG).await;
                set_data(&ctx, sender, "GBConfig", py_int(&msg)?).await;
            } else {
                event.respond(tr("manage_user.digits_only", &[])).await?;
            }
            return stop_propagation();
        }
        STEP_GB_CONFIG if !msg.is_empty() => {
            if py_isdigit(&msg) {
                set_step(&ctx, sender, STEP_TIME_CONFIG).await;
                set_data(&ctx, sender, "TimeConfig", py_int(&msg)?).await;
                let all_panels = panels_repo::get_all_panels(&ctx.app.db).await?;
                let buttons: Vec<InlineButton> = all_panels
                    .iter()
                    .map(|panel| {
                        InlineButton::inline(panel.name.clone(), format!("MakeConfig:{}", panel.code))
                    })
                    .collect();
                let mut rows: InlineRows = buttons.chunks(3).map(<[_]>::to_vec).collect();
                rows.push(vec![InlineButton::inline(tr("common.cancel", &[]), "DataCancel")]);
                event
                    .respond(tr("manage_user.choose_panel", &[]))
                    .buttons(rows)
                    .await?;
            } else {
                event.respond(tr("manage_user.digits_only", &[])).await?;
            }
            return stop_propagation();
        }
        STEP_ADMIN_BULK_DELETE if has_text(&msg) && !is_text("common.back_to_panel", &msg) => {
            process_bulk_delete(&event, &msg).await?;
        }
        STEP_ADMIN_SEARCH_CONFIG if !msg.is_empty() && !is_text("common.back_to_panel", &msg) => {
            process_search_config(&event, &msg).await?;
        }
        STEP_MTO_USER if !is_text("common.back_to_panel", &msg) => {
            if py_isdigit(&msg) {
                let user_id = py_int(&msg)?;
                if find_user(&ctx, user_id).await.is_some() {
                    event
                        .respond(
                            build_manage_user_menu_text(&ctx, user_id, &tr("manage_user.menu_prompt", &[]))
                                .await,
                        )
                        .buttons(create_inline_manageuser(&ctx, user_id).await)
                        .await?;
                    set_step(&ctx, sender, STEP_MTO_USER_INFO).await;
                } else {
                    event.respond(tr("manage_user.user_not_found", &[])).await?;
                }
            } else {
                event.respond(tr("manage_user.numeric_id_only", &[])).await?;
            }
        }
        STEP_CONFIRM_USER_PHONE if !msg.is_empty() => {
            process_confirm_phone(&event, &msg).await?;
        }
        _ => {}
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new().incoming().from_users(admins),
        msg_manage_user_admin,
    )?;
    Ok(())
}
