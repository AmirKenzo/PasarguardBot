use pgb_core::i18n::{I18n, Placeholder, tr};
pub mod reseller;
pub mod service;

use pgb_domain::db::SqlValue;
use pgb_domain::repo::{panels as panels_repo, reseller_accounts, services, user as user_repo};
use pgb_panel::PanelError;
use pgb_services::LogText;
use pgb_services::billing::panel_tools::panel_client;
use pgb_services::billing::user_state::{delete_data, get_data, get_step, set_data, set_step};
use pgb_services::payments::support::log_type;
use pgb_services::users::admin_profile::{build_manage_user_menu_text, display_user_info_admin};
use pgb_telegram::ParseMode;
use serde_json::Value;

use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult, stop_propagation};
use crate::keyboards::admin::{build_admin_reseller_list_buttons, create_inline_manageuser, home_back};
use crate::keyboards::markup::InlineButton;
use crate::plugins::PluginContext;
use crate::plugins::user::services::helpers::{date_stamps, find_user};

use self::reseller::handle_admin_reseller_callbacks;
pub use self::service::{handle_manage_user_service_callbacks, is_manage_user_service_callback};
use super::service::{admin_service_list_page, display_user_services_admin, py_int};
use super::states::{
    STEP_ADMIN_BULK_DELETE, STEP_ADMIN_SEARCH_CONFIG, STEP_CONFIRM_USER_PHONE, STEP_MTO_USER_INFO,
};

fn second_int(data: &str) -> anyhow::Result<i64> {
    py_int(data.split(':').nth(1).unwrap_or_default())
}

async fn alert(event: &CallbackEvent, text: impl Into<String>) -> HandlerResult {
    event.answer_alert(text).await?;
    Ok(())
}

async fn show_user_info(event: &CallbackEvent, user_id: i64) -> HandlerResult {
    if let Some((text, keyboard)) = display_user_info_admin(event.ctx(), user_id).await? {
        event.edit(text).buttons(keyboard).await?;
    }
    Ok(())
}

async fn show_manage_menu(event: &CallbackEvent, user_id: i64, header: &str) -> HandlerResult {
    let ctx = event.ctx();
    event
        .edit(build_manage_user_menu_text(ctx, user_id, header).await)
        .buttons(create_inline_manageuser(ctx, user_id).await)
        .await?;
    Ok(())
}

fn back_to_user(user_id: i64) -> InlineButton {
    InlineButton::inline(
        tr("common.back_plain", &[]),
        format!("BackToUserManagement:{user_id}"),
    )
}

fn block(title: &str, items: &[String]) -> String {
    const MAX_SHOW: usize = 50;
    if items.is_empty() {
        return String::new();
    }
    let line = items
        .iter()
        .take(MAX_SHOW)
        .cloned()
        .collect::<Vec<_>>()
        .join("`, `");
    let tail = if items.len() > MAX_SHOW {
        format!("\n_(+{} more)_", items.len() - MAX_SHOW)
    } else {
        String::new()
    };
    format!("**{title}** ({})\n`{line}`{tail}\n\n", items.len())
}

fn fail_block(title: &str, items: &[(String, String)]) -> String {
    const MAX_SHOW: usize = 50;
    if items.is_empty() {
        return String::new();
    }
    let line = items
        .iter()
        .take(MAX_SHOW)
        .map(|(user, reason)| format!("`{user}` — {reason}"))
        .collect::<Vec<_>>()
        .join("\n");
    let tail = if items.len() > MAX_SHOW {
        format!("\n_(+{} more)_", items.len() - MAX_SHOW)
    } else {
        String::new()
    };
    format!("**{title}** ({})\n{line}{tail}\n\n", items.len())
}

fn truncate(text: String, note: &str) -> String {
    if text.chars().count() > 4000 {
        let head: String = text.chars().take(3990).collect();
        format!("{head}\n\n{note}")
    } else {
        text
    }
}

fn panel_error_reason(err: &anyhow::Error) -> String {
    match err.downcast_ref::<PanelError>() {
        Some(PanelError::Status(status)) => format!("HTTP {}", status.status),
        Some(PanelError::Transport(source)) if source.is_timeout() => "ReadTimeout".into(),
        Some(PanelError::Transport(source)) if source.is_connect() => "ConnectError".into(),
        Some(PanelError::Transport(_)) => "RequestError".into(),
        Some(PanelError::Decode { .. }) => "ValidationError".into(),
        Some(_) => "PanelError".into(),
        None => "ValueError".into(),
    }
}

async fn bulk_delete_confirm(event: &CallbackEvent, data: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let sender = event.sender_id();
    let parts: Vec<&str> = data.split(':').collect();
    if parts.len() != 2 {
        return alert(event, "Invalid data.").await;
    }
    let mode = parts[1];
    if !matches!(mode, "db" | "panel" | "both") {
        return alert(event, "Invalid mode.").await;
    }
    let raw = get_data(ctx, sender, "AdminBulkDeleteData").await;
    let payload = match raw {
        Value::Null => None,
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => match serde_json::from_str::<Value>(&text) {
            Ok(value) => Some(value),
            Err(_) => {
                alert(event, "Invalid stored data.").await?;
                delete_data(ctx, sender, "AdminBulkDeleteData").await;
                return Ok(());
            }
        },
        other => Some(other),
    };
    let Some(payload) = payload else {
        return alert(event, "Session expired or already applied.").await;
    };
    let target_user_id = match &payload["target_user_id"] {
        Value::Number(number) => number
            .as_i64()
            .ok_or_else(|| anyhow::anyhow!("invalid target_user_id"))?,
        Value::String(text) => py_int(text)?,
        other => anyhow::bail!("invalid target_user_id: {other}"),
    };
    let entries = payload["services"].as_array().cloned().unwrap_or_default();
    let mut db_ok: Vec<String> = Vec::new();
    let db_fail: Vec<String> = Vec::new();
    let mut panel_ok: Vec<String> = Vec::new();
    let mut panel_fail: Vec<(String, String)> = Vec::new();
    for entry in &entries {
        let code = entry["code"].as_i64().unwrap_or(0);
        let username = entry["username"].as_str().unwrap_or_default().to_string();
        let in_panel_code = entry["in_panel"].as_i64().unwrap_or(0);
        let on_panel = entry["on_panel"].as_bool().unwrap_or(false);
        if matches!(mode, "db" | "both") && code != 0 {
            services::delete_service(db, code).await;
            db_ok.push(username.clone());
        }
        if matches!(mode, "panel" | "both") && on_panel && in_panel_code != 0 {
            match panels_repo::get_panel_by_code(db, in_panel_code)
                .await
                .ok()
                .flatten()
            {
                Some(panel) => {
                    let panel_userid = entry["panel_userid"].as_i64().filter(|id| *id != 0);
                    let outcome = async {
                        let Some(panel_userid) = panel_userid else {
                            anyhow::bail!("panel_userid not synced");
                        };
                        panel_client(&panel).remove_user_by_id(panel_userid).await?;
                        anyhow::Ok(())
                    }
                    .await;
                    match outcome {
                        Ok(()) => panel_ok.push(username.clone()),
                        Err(err) => panel_fail.push((username.clone(), panel_error_reason(&err))),
                    }
                }
                None => panel_fail.push((username.clone(), "panel not found".into())),
            }
        } else if matches!(mode, "panel" | "both") && in_panel_code != 0 && !on_panel {
            panel_fail.push((username.clone(), "was not on panel".into()));
        }
    }
    delete_data(ctx, sender, "AdminBulkDeleteData").await;

    let mut done_parts = vec![tr(
        "manage_user.bulk_result_target",
        &[("user_id", &target_user_id), ("mode", &mode)],
    )];
    if matches!(mode, "db" | "both") {
        done_parts.push(block(&tr("manage_user.bulk_ok_db", &[]), &db_ok));
        done_parts.push(block(&tr("manage_user.bulk_failed_db", &[]), &db_fail));
    }
    if matches!(mode, "panel" | "both") {
        done_parts.push(block(&tr("manage_user.bulk_ok_panel", &[]), &panel_ok));
        if !panel_fail.is_empty() {
            done_parts.push(fail_block(&tr("manage_user.bulk_failed_panel", &[]), &panel_fail));
        }
    }
    let mut done_msg = done_parts.concat().trim().to_string();
    if done_msg.is_empty() {
        done_msg = tr("manage_user.bulk_done", &[]);
    }
    let done_msg = truncate(done_msg, &tr("manage_user.message_shortened", &[]));
    event
        .edit(done_msg)
        .buttons(vec![vec![InlineButton::inline(
            tr("manage_user.back_to_menu_button", &[]),
            format!("BackToUserManagement:{target_user_id}"),
        )]])
        .await?;

    let (mf, jf) = date_stamps();
    let log_in = |lang: &str| {
        let t = |key: &str, placeholders: &[Placeholder<'_>]| I18n::global().t(key, Some(lang), placeholders);
        let codes = |key: &str, items: &[String]| {
            if items.is_empty() {
                String::new()
            } else {
                t(key, &[("count", &items.len()), ("names", &items.join("`, `"))])
            }
        };
        let mut log = t(
            "admin_logs.bulk_delete",
            &[
                ("user_id", &target_user_id),
                ("mode", &mode),
                ("mf", &mf),
                ("jf", &jf),
            ],
        );
        if matches!(mode, "db" | "both") {
            log.push_str(&codes("admin_logs.bulk_deleted_db", &db_ok));
            log.push_str(&codes("admin_logs.bulk_failed_db", &db_fail));
        }
        if matches!(mode, "panel" | "both") {
            log.push_str(&codes("admin_logs.bulk_deleted_panel", &panel_ok));
            if !panel_fail.is_empty() {
                let lines = panel_fail
                    .iter()
                    .map(|(user, reason)| format!("`{user}` — {reason}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                log.push_str(&t("admin_logs.bulk_failed_panel", &[("lines", &lines)]));
            }
        }
        truncate(log, &t("admin_logs.log_shortened", &[]))
    };
    let log = LogText::new(log_in("fa"), log_in("en")).about(target_user_id);
    ctx.enqueue_log_markdown(log_type::OTHER, log).await;
    Ok(())
}

async fn toggle_safe_mode(event: &CallbackEvent, user_id: i64) -> HandlerResult {
    let ctx = event.ctx();
    let Some(user) = find_user(ctx, user_id).await else {
        return alert(event, tr("reseller.user_not_found", &[])).await;
    };
    let enabled = user.safe_mode != Some(true);
    user_repo::update_user(&ctx.app.db, user_id, vec![("safe_mode", SqlValue::from(enabled))]).await?;
    let status = if enabled {
        tr("manage_user.safe_mode_on", &[])
    } else {
        tr("manage_user.safe_mode_off", &[])
    };
    event
        .answer_text(tr(
            "manage_user.safe_mode_changed",
            &[("user_id", &user_id), ("status", &status)],
        ))
        .await?;
    show_user_info(event, user_id).await
}

async fn callback_manage_user_admin(event: CallbackEvent) -> HandlerResult {
    let data = event.data_str();
    if handle_admin_reseller_callbacks(&event, &data).await? {
        return Ok(());
    }
    if is_manage_user_service_callback(&data) {
        handle_manage_user_service_callbacks(&event, &data).await?;
        return stop_propagation();
    }
    let ctx = event.ctx().clone();
    let sender = event.sender_id();
    let in_user_info = || async { get_step(&ctx, sender).await.as_deref() == Some(STEP_MTO_USER_INFO) };

    if data.starts_with("MToUser_listSv:") && in_user_info().await {
        display_user_services_admin(&event, second_int(&data)?, 1).await?;
    } else if data.starts_with("MToUser_resellers:") && in_user_info().await {
        let user_id = second_int(&data)?;
        let accounts = reseller_accounts::get_accounts_by_user(&ctx.app.db, user_id).await;
        if accounts.is_empty() {
            return alert(&event, tr("manage_user.no_resellers", &[])).await;
        }
        event
            .edit(tr(
                "manage_user.resellers_title",
                &[("user_id", &user_id), ("count", &accounts.len())],
            ))
            .buttons(build_admin_reseller_list_buttons(user_id, &accounts))
            .parse_mode(ParseMode::Markdown)
            .await?;
    } else if data.starts_with("AdminSearchConfig:") {
        let target = second_int(&data)?;
        set_data(&ctx, sender, "AdminSearchConfigTargetUserId", target.to_string()).await;
        set_step(&ctx, sender, STEP_ADMIN_SEARCH_CONFIG).await;
        event
            .edit(tr("manage_user.search_prompt", &[]))
            .buttons(back_to_user(target))
            .await?;
    } else if data.starts_with("BulkDeleteConfigs:") {
        let target = second_int(&data)?;
        set_data(&ctx, sender, "AdminBulkDeleteTargetUserId", target.to_string()).await;
        set_step(&ctx, sender, STEP_ADMIN_BULK_DELETE).await;
        event
            .edit(tr("manage_user.bulk_delete_prompt", &[]))
            .buttons(back_to_user(target))
            .await?;
    } else if data.starts_with("BackToUserManagement:") {
        let user_id = second_int(&data)?;
        delete_data(&ctx, sender, "AdminSearchConfigTargetUserId").await;
        delete_data(&ctx, sender, "AdminBulkDeleteTargetUserId").await;
        delete_data(&ctx, sender, "AdminBulkDeleteData").await;
        show_manage_menu(&event, user_id, &tr("manage_user.went_back", &[])).await?;
        set_step(&ctx, sender, STEP_MTO_USER_INFO).await;
    } else if data.starts_with("BackToServiceListAdmin:") {
        let admin_user = find_user(&ctx, sender).await;
        let page = admin_service_list_page(admin_user.and_then(|user| user.page));
        display_user_services_admin(&event, second_int(&data)?, page).await?;
    } else if data.starts_with("PrevServiceAdmin") || data.starts_with("NextServiceAdmin") {
        let parts: Vec<&str> = data.split(':').collect();
        if parts.len() == 3 {
            let mut page = py_int(parts[1])?;
            match parts[0] {
                "PrevServiceAdmin" => page -= 1,
                "NextServiceAdmin" => page += 1,
                _ => {}
            }
            let page = page.max(1);
            user_repo::update_user(&ctx.app.db, sender, vec![("page", SqlValue::from(page))]).await?;
            display_user_services_admin(&event, py_int(parts[2])?, page).await?;
        } else {
            event.respond(tr("services.invalid_data", &[])).await?;
        }
    } else if let Some(raw) = data.strip_prefix("confirm_phone_") {
        let user_id = py_int(raw)?;
        event
            .respond(tr("manage_user.phone_prompt", &[("user_id", &user_id)]))
            .buttons(home_back())
            .await?;
        set_step(&ctx, sender, STEP_CONFIRM_USER_PHONE).await;
        set_data(&ctx, sender, "confirmPhoneUserId", user_id.to_string()).await;
    } else if data.starts_with("BulkDeleteConfirm:") {
        bulk_delete_confirm(&event, &data).await?;
    } else if data.starts_with("ToggleSafeMode:") {
        toggle_safe_mode(&event, second_int(&data)?).await?;
    } else if data.starts_with("ResetTest:") {
        let user_id = second_int(&data)?;
        user_repo::update_user(&ctx.app.db, user_id, vec![("tested", SqlValue::from(false))]).await?;
        event
            .answer_text(tr("manage_user.trial_reset", &[("user_id", &user_id)]))
            .await?;
        show_user_info(&event, user_id).await?;
    } else if data.starts_with("UserInfo:") {
        show_user_info(&event, second_int(&data)?).await?;
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(
        CallbackFilter::new().func_sync(|event: &CallbackEvent| event.bot().is_admin(event.sender_id())),
        callback_manage_user_admin,
    )?;
    Ok(())
}
