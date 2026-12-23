use anyhow::Context;
use pgb_core::i18n::{is_text, tr};
use pgb_domain::crypto::encrypt_data;
use pgb_domain::format::conversions::convert_storage;
use pgb_domain::format::traffic::PyNum;
use pgb_domain::pyfmt::{float_repr, fmt_int_commas};
use pgb_domain::repo::{keyboards as keyboards_repo, panels as panels_repo, secrets};
use pgb_panel::PanelError;
use pgb_panel::PanelType;
use pgb_panel::auth::{TokenError, verify_panel_password, verify_panel_token};
use pgb_services::billing::panel_tools::parse_single_config_link_indexes;
use pgb_services::lifecycle::{MAX_EXPIRED_GRACE_DAYS, MIN_EXPIRED_GRACE_DAYS};
use pgb_services::panels::auth::authenticator;
use pgb_services::panels::feature_settings::{
    CustomBuyField, PlanUpdate, add_time_plan_to_feature_settings, add_volume_plan_to_feature_settings,
    save_manual_locations_text, summarize_single_config_link_selection,
    update_custom_buy_in_feature_settings, update_time_plan_in_feature_settings,
    update_volume_plan_in_feature_settings, validate_locations_text, validate_node_prefix,
};
use pgb_services::panels::groups::{
    AUTH_API_KEY, AUTH_PASSWORD, GroupList, PANEL_AUTH_PLACEHOLDER_USERNAME, build_add_panel_group_message,
    cache_panel_groups, get_add_panel_type, groups_to_value,
};
use pgb_services::webapp::panel_settings::{get_panel_time_plan, get_panel_volume_plan, panel_node_prefixes};
use serde_json::{Value, json};

use super::locations_view::build_locations_view;
use super::service::{
    build_group_selection_buttons, build_panel_expired_delete_content, build_panel_test_settings_content,
    digits_value, display_panels, load_panel, mutate_panel_feature_settings, normalize_price,
    panel_api_error_text, parse_stored_id, py_float, token_error_text, token_prompt, value_text,
};
use super::states::{LOCATIONS_PANEL_KEY, STEP_WAITING_LOCATIONS};
use crate::framework::{
    EditBuilder, EditTarget, EventCommon, HandlerResult, MessageEvent, MessageFilter, SendBuilder,
    stop_propagation,
};
use crate::keyboards::admin::{panel_back, panel_xui_buttons};
use crate::keyboards::common::extract_custom_emoji_document_id;
use crate::keyboards::home::bhome_buttons;
use crate::keyboards::{InlineButton, InlineRows};
use crate::plugins::PluginContext;
use crate::shared::keyboards::panel_buttons::{
    build_panel_time_plan_info_buttons, build_panel_time_plans_admin_buttons,
    build_panel_volume_plan_info_buttons, build_panel_volume_plans_admin_buttons,
    create_panel_display_config_submenu, create_time_plan_display_config_submenu,
    create_volume_plan_display_config_submenu, ensure_panel_display_record, panel_display_config_text,
    panel_display_keyboard_key, panel_time_plan_info_text, panel_time_plans_admin_text,
    panel_volume_plan_info_text, panel_volume_plans_admin_text, time_plan_display_config_text,
    volume_plan_display_config_text,
};
use crate::state;

fn row(label: impl Into<String>, data: impl Into<String>) -> InlineRows {
    vec![vec![InlineButton::inline(label, data.into())]]
}

fn stored(value: &Value) -> String {
    value_text(value).unwrap_or_else(|| "None".to_string())
}

fn step_part(step: &str, index: usize) -> anyhow::Result<i64> {
    let part = step
        .split(':')
        .nth(index)
        .with_context(|| format!("list index out of range: {step}"))?;
    part.trim()
        .parse()
        .with_context(|| format!("invalid literal for int() with base 10: '{part}'"))
}

async fn delete_previous(event: &MessageEvent) {
    let _ = event
        .client()
        .delete_messages(event.chat_id(), &[event.id() - 1], true)
        .await;
}

fn send(event: &MessageEvent, text: impl Into<String>) -> SendBuilder {
    SendBuilder::new(event.client().clone(), event.sender_id(), text)
}

async fn panel_admin_message_handler(event: MessageEvent) -> HandlerResult {
    let msg = event.text().trim().to_string();
    let user_id = event.sender_id();
    let ctx = event.ctx().clone();
    let ctx = &ctx;
    let step = state::get_step(ctx, user_id).await;
    let step_str = step.as_deref().unwrap_or("");
    let has_msg = !msg.is_empty();

    if step_str == "ChangePanelUrl" && has_msg {
        delete_previous(&event).await;
        let id_panel = stored(&state::get_data(ctx, user_id, "ChangePanelUrl").await);
        let new_url = msg.trim().trim_end_matches('/').to_string();
        if new_url.is_empty() {
            event
                .respond(tr("admin_panels.invalid_url", &[]))
                .buttons(row(tr("common.back", &[]), format!("panel_auth_type:{id_panel}")))
                .await?;
            return Ok(());
        }
        panels_repo::update_panel(&ctx.app.db, id_panel.as_str(), vec![("base_url", json!(new_url))]).await?;
        event
            .respond(tr(
                "admin_panels.url_updated",
                &[("url", &new_url), ("panel_id", &id_panel)],
            ))
            .buttons(vec![
                vec![InlineButton::inline(
                    tr("admin_panels.login_settings_button", &[]),
                    format!("panel_auth_type:{id_panel}"),
                )],
                vec![InlineButton::inline(
                    tr("common.back_to_panel", &[]),
                    format!("panel_info:{id_panel}"),
                )],
            ])
            .await?;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "panel").await;
        return Ok(());
    }

    if step_str == "SetPanelLoginPath" && has_msg {
        delete_previous(&event).await;
        let id_panel = stored(&state::get_data(ctx, user_id, "SetPanelLoginPath").await);
        let login_path = if msg.trim() == "-" {
            String::new()
        } else {
            msg.trim().trim_end_matches('/').to_string()
        };
        panels_repo::update_panel(
            &ctx.app.db,
            id_panel.as_str(),
            vec![("admin_login_path", json!(login_path))],
        )
        .await?;
        let shown = if login_path.is_empty() {
            tr("admin_panels.login_path_empty", &[])
        } else {
            login_path
        };
        event
            .respond(tr(
                "admin_panels.login_path_saved",
                &[("path", &shown), ("panel_id", &id_panel)],
            ))
            .buttons(row(
                tr("common.back_plain", &[]),
                format!("panel_info:{id_panel}"),
            ))
            .await?;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "panel").await;
        return Ok(());
    }

    if step_str == "SetPanelTunnelUrl" && has_msg {
        delete_previous(&event).await;
        let id_panel = stored(&state::get_data(ctx, user_id, "SetPanelTunnelUrl").await);
        let tunnel_url = msg.trim().trim_end_matches('/').to_string();
        panels_repo::update_panel(
            &ctx.app.db,
            id_panel.as_str(),
            vec![("tunnel_url", json!(tunnel_url))],
        )
        .await?;
        event
            .respond(tr(
                "admin_panels.tunnel_url_saved",
                &[("url", &tunnel_url), ("panel_id", &id_panel)],
            ))
            .buttons(row(
                tr("common.back_plain", &[]),
                format!("panel_info:{id_panel}"),
            ))
            .await?;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "panel").await;
        return Ok(());
    }

    if step_str == "ChangePanelName" && has_msg {
        delete_previous(&event).await;
        let id_panel = stored(&state::get_data(ctx, user_id, "ChangePanelName").await);
        panels_repo::update_panel(&ctx.app.db, id_panel.as_str(), vec![("name", json!(msg))]).await?;
        event
            .respond(tr(
                "admin_panels.name_changed",
                &[("name", &msg), ("panel_id", &id_panel)],
            ))
            .buttons(row(
                tr("common.back_plain", &[]),
                format!("panel_info:{id_panel}"),
            ))
            .await?;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "panel").await;
        return Ok(());
    }

    if is_text("admin_menu.panels", &msg) {
        state::set_step(ctx, user_id, "Menu_panels").await;
        send(&event, tr("admin_panels.welcome", &[]))
            .buttons(panel_xui_buttons())
            .await?;
        return Ok(());
    }

    if msg == "🏠" {
        state::set_step(ctx, user_id, "home").await;
        let markup = bhome_buttons(ctx, user_id).await?;
        send(&event, tr("start.home", &[])).buttons(markup).await?;
        return Ok(());
    }

    if is_text("admin_keyboards.panels_status", &msg) {
        state::set_step(ctx, user_id, "Menu_panels").await;
        display_panels(ctx, user_id, 1, None).await?;
        return Ok(());
    }

    if is_text("admin_keyboards.add_panel", &msg) {
        state::set_step(ctx, user_id, "addPanel_name").await;
        send(&event, tr("admin_panels.name_prompt", &[]))
            .buttons(panel_back())
            .await?;
        return Ok(());
    }

    if step_str == "addPanel_name"
        && !is_text("common.back_to_panel", &msg)
        && !is_text("admin_keyboards.add_panel", &msg)
    {
        state::set_data(ctx, user_id, "name", msg.clone()).await;
        let types = PanelType::ALL
            .into_iter()
            .map(|kind| {
                vec![InlineButton::inline(
                    kind.label(),
                    format!("panel_add_type:{}", kind.as_str()),
                )]
            })
            .collect::<InlineRows>();
        send(&event, tr("panel_types.choose_type", &[]))
            .buttons(types)
            .await?;
        state::set_step(ctx, user_id, "AddPanel_type").await;
        return Ok(());
    }

    if step_str == "AddPanel_url" && !is_text("common.back_to_panel", &msg) {
        state::set_data(ctx, user_id, "url", msg.trim().trim_end_matches('/').to_string()).await;
        let kind = get_add_panel_type(ctx, user_id).await;
        if !kind.supports_password_login() {
            send(&event, token_prompt(kind)).await?;
            state::set_step(ctx, user_id, "AddPanel_api_key").await;
            return Ok(());
        }
        send(&event, tr("admin_panels.login_method_prompt", &[]))
            .buttons(vec![
                vec![InlineButton::inline(
                    tr("admin_panels.password_login_button", &[]),
                    "panel_add_auth:password",
                )],
                vec![InlineButton::inline("🔑 API Key", "panel_add_auth:api_key")],
            ])
            .await?;
        state::set_step(ctx, user_id, "AddPanel_auth_type").await;
        return Ok(());
    }

    if step_str == "AddPanel_username" && !is_text("common.back_to_panel", &msg) {
        state::set_data(ctx, user_id, "username", msg.clone()).await;
        send(&event, tr("admin_panels.password_prompt", &[])).await?;
        state::set_step(ctx, user_id, "AddPanel_password").await;
        return Ok(());
    }

    if step_str == "AddPanel_api_key" && !is_text("common.back_to_panel", &msg) {
        let panel_url = value_text(&state::get_data(ctx, user_id, "url").await).unwrap_or_default();
        let api_key = msg.trim().to_string();
        let http = authenticator(ctx).http().clone();
        let kind = get_add_panel_type(ctx, user_id).await;
        let result: Result<(), TokenError> = async {
            let client = verify_panel_token(http, kind, &panel_url, &api_key).await?;
            state::set_data(ctx, user_id, "auth_type", AUTH_API_KEY).await;
            state::set_data(ctx, user_id, "username", PANEL_AUTH_PLACEHOLDER_USERNAME).await;
            state::set_data(ctx, user_id, "api_key", api_key.clone()).await;
            let groups = client.list_groups().await?;
            send_add_group_selection(&event, groups).await;
            state::set_step(ctx, user_id, "AddPanel_select_group").await;
            Ok(())
        }
        .await;
        match result {
            Ok(()) => {}
            Err(err @ TokenError::MissingPermissions(_)) => {
                event.respond(token_error_text(kind, &err)).await?;
            }
            Err(TokenError::Panel(err)) => report_add_panel_error(&event, &err).await?,
        }
        return Ok(());
    }

    if step_str == "AddPanel_password" && !is_text("common.back_to_panel", &msg) {
        let panel_url = value_text(&state::get_data(ctx, user_id, "url").await).unwrap_or_default();
        let panel_username = value_text(&state::get_data(ctx, user_id, "username").await).unwrap_or_default();
        let panel_password = msg.clone();
        let http = authenticator(ctx).http().clone();
        let result: Result<(), PanelError> = async {
            let (client, _token) =
                verify_panel_password(http, &panel_url, &panel_username, &panel_password).await?;
            state::set_data(ctx, user_id, "auth_type", AUTH_PASSWORD).await;
            state::set_data(ctx, user_id, "password", panel_password.clone()).await;
            let groups = client.list_groups().await?;
            send_add_group_selection(&event, groups).await;
            state::set_step(ctx, user_id, "AddPanel_select_group").await;
            Ok(())
        }
        .await;
        if let Err(err) = result {
            report_add_panel_error(&event, &err).await?;
        }
        return Ok(());
    }

    if step_str == "ChangePanelAuth_username" && has_msg {
        state::set_data(ctx, user_id, "change_panel_auth_username", msg.trim().to_string()).await;
        let panel_code = stored(&state::get_data(ctx, user_id, "change_panel_auth_code").await);
        send(&event, tr("admin_panels.new_password_prompt", &[]))
            .buttons(row(
                tr("common.cancel", &[]),
                format!("panel_auth_type:{panel_code}"),
            ))
            .await?;
        state::set_step(ctx, user_id, "ChangePanelAuth_password").await;
        return Ok(());
    }

    if step_str == "ChangePanelAuth_password" && has_msg {
        let panel_code = stored(&state::get_data(ctx, user_id, "change_panel_auth_code").await);
        let Some(panel) = panels_repo::get_panel_by_code(&ctx.app.db, panel_code.as_str()).await? else {
            event.respond(tr("admin_panels.panel_not_found_dot", &[])).await?;
            state::clear_user(ctx, user_id).await;
            state::set_step(ctx, user_id, "panel").await;
            return Ok(());
        };
        let username = value_text(&state::get_data(ctx, user_id, "change_panel_auth_username").await)
            .unwrap_or_default();
        let password = msg.trim().to_string();
        let http = authenticator(ctx).http().clone();
        match verify_panel_password(http, &panel.base_url, &username, &password).await {
            Ok((_, cookie)) => {
                let key = secrets::get_crypto_key()?;
                panels_repo::update_panel(
                    &ctx.app.db,
                    panel_code.as_str(),
                    vec![
                        ("auth_type", json!(AUTH_PASSWORD)),
                        ("username", json!(username)),
                        ("password", json!(encrypt_data(&password, &key))),
                        ("cookie", json!(cookie.expose())),
                    ],
                )
                .await?;
                state::clear_user(ctx, user_id).await;
                state::set_step(ctx, user_id, "panel").await;
                event
                    .respond(tr("admin_panels.login_changed_to_password", &[]))
                    .buttons(row(
                        tr("common.back_plain", &[]),
                        format!("panel_info:{panel_code}"),
                    ))
                    .await?;
            }
            Err(err) => {
                event.respond(panel_api_error_text(&err)).await?;
                tracing::error!("Change panel auth error: {err}");
            }
        }
        return Ok(());
    }

    if step_str == "ChangePanelAuth_api_key" && has_msg {
        let panel_code = stored(&state::get_data(ctx, user_id, "change_panel_auth_code").await);
        let Some(panel) = panels_repo::get_panel_by_code(&ctx.app.db, panel_code.as_str()).await? else {
            event.respond(tr("admin_panels.panel_not_found_dot", &[])).await?;
            state::clear_user(ctx, user_id).await;
            state::set_step(ctx, user_id, "panel").await;
            return Ok(());
        };
        let api_key = msg.trim().to_string();
        let http = authenticator(ctx).http().clone();
        match verify_panel_token(http, panel.kind(), &panel.base_url, &api_key).await {
            Ok(_) => {
                panels_repo::update_panel(
                    &ctx.app.db,
                    panel_code.as_str(),
                    vec![
                        ("auth_type", json!(AUTH_API_KEY)),
                        ("username", json!(PANEL_AUTH_PLACEHOLDER_USERNAME)),
                        ("password", json!("")),
                        ("cookie", json!(api_key)),
                    ],
                )
                .await?;
                state::clear_user(ctx, user_id).await;
                state::set_step(ctx, user_id, "panel").await;
                event
                    .respond(tr("admin_panels.login_changed_to_api_key", &[]))
                    .buttons(row(
                        tr("common.back_plain", &[]),
                        format!("panel_info:{panel_code}"),
                    ))
                    .await?;
            }
            Err(err) => {
                event.respond(token_error_text(panel.kind(), &err)).await?;
                tracing::error!("Change panel auth error: {err:?}");
            }
        }
        return Ok(());
    }

    if step_str.starts_with("edit_panel_display:") && has_msg {
        let parts: Vec<&str> = step_str.split(':').collect();
        let panel_code = match parts.get(1) {
            Some(part) => Some(
                part.trim()
                    .parse::<i64>()
                    .with_context(|| format!("invalid literal for int(): '{part}'"))?,
            ),
            None => None,
        };
        let Some(panel_code) = panel_code else {
            event.respond(tr("admin_panels.invalid_panel", &[])).await?;
            return Ok(());
        };
        let Some(panel) = load_panel(ctx, panel_code).await? else {
            event.respond(tr("admin_panels.panel_not_found_dot", &[])).await?;
            return Ok(());
        };
        let key = panel_display_keyboard_key(panel_code);
        let success = if msg.trim().to_lowercase() == "/skip" {
            keyboards_repo::delete_button(&ctx.app.db, &key).await;
            tr("admin_panels.display_text_cleared", &[])
        } else {
            ensure_panel_display_record(&ctx.app.db, &panel).await;
            if keyboards_repo::set_button_text(&ctx.app.db, &key, msg.trim(), None).await {
                tr("admin_panels.text_saved", &[])
            } else {
                tr("admin_panels.save_failed", &[])
            }
        };
        let button = keyboards_repo::get_button(&ctx.app.db, &key).await;
        let prev_msg_id = parse_stored_id(&state::get_data(ctx, user_id, "edit_panel_display_msg_id").await);
        let body = format!(
            "{success}\n\n{}",
            panel_display_config_text(&panel, button.as_ref())
        );
        let config_buttons = create_panel_display_config_submenu(panel_code);
        let edited = match prev_msg_id {
            Some(message_id) => EditBuilder::new(
                event.client().clone(),
                EditTarget {
                    chat_id: user_id,
                    message_id: message_id as i32,
                },
                Some(body.clone()),
            )
            .buttons(config_buttons.clone())
            .await
            .is_ok(),
            None => false,
        };
        if !edited {
            event.respond(body).buttons(config_buttons).await?;
        }
        state::delete_data(ctx, user_id, "edit_panel_display_msg_id").await;
        state::set_step(ctx, user_id, "panel").await;
        return stop_propagation();
    }

    if step_str.starts_with("add_volume_plan_storage:") && has_msg {
        let panel_code = step_part(step_str, 1)?;
        let Some(volume) = py_float(&msg) else {
            event.respond(tr("admin_panels.numbers_only_volume", &[])).await?;
            return Ok(());
        };
        if volume <= 0.0 {
            event.respond(tr("admin_panels.volume_not_positive", &[])).await?;
            return Ok(());
        }
        let volume_text = float_repr(volume);
        state::set_data(ctx, user_id, "pending_volume_plan_storage", volume_text.clone()).await;
        state::set_step(ctx, user_id, &format!("add_volume_plan_price:{panel_code}")).await;
        event
            .respond(tr(
                "admin_panels.volume_plan_price_prompt",
                &[("volume", &volume_text)],
            ))
            .buttons(row(
                tr("common.back", &[]),
                format!("panel_volume_plans:{panel_code}"),
            ))
            .await?;
        return Ok(());
    }

    if step_str.starts_with("add_volume_plan_price:") && has_msg {
        let panel_code = step_part(step_str, 1)?;
        let Some(price) = digits_value(&normalize_price(&msg)) else {
            event.respond(tr("admin_panels.price_not_a_number", &[])).await?;
            return Ok(());
        };
        let storage_raw = value_text(&state::get_data(ctx, user_id, "pending_volume_plan_storage").await)
            .filter(|text| !text.is_empty());
        let Some(storage_raw) = storage_raw else {
            event.respond(tr("admin_panels.volume_missing", &[])).await?;
            state::set_step(ctx, user_id, "panel").await;
            return Ok(());
        };
        let storage_gb = py_float(&storage_raw)
            .with_context(|| format!("could not convert string to float: '{storage_raw}'"))?;
        let saved = mutate_panel_feature_settings(ctx, panel_code, |settings| {
            add_volume_plan_to_feature_settings(settings, storage_gb, price);
        })
        .await?;
        if saved {
            state::delete_data(ctx, user_id, "pending_volume_plan_storage").await;
            state::set_step(ctx, user_id, "panel").await;
            let panel = load_panel(ctx, panel_code).await?;
            event
                .respond(tr(
                    "admin_panels.volume_plan_added",
                    &[
                        ("volume", &float_repr(storage_gb)),
                        ("price", &fmt_int_commas(price)),
                    ],
                ))
                .buttons(row(
                    tr("common.back", &[]),
                    format!("panel_volume_plans:{panel_code}"),
                ))
                .await?;
            if let Some(panel) = panel {
                send(&event, panel_volume_plans_admin_text(&panel))
                    .buttons(build_panel_volume_plans_admin_buttons(&panel))
                    .await?;
            }
        } else {
            event.respond(tr("admin_panels.plan_save_failed", &[])).await?;
        }
        return Ok(());
    }

    if step_str.starts_with("add_time_plan_duration:") && has_msg {
        let panel_code = step_part(step_str, 1)?;
        let Some(duration_days) = digits_value(&msg).filter(|days| *days > 0) else {
            event.respond(tr("admin_panels.days_not_a_number", &[])).await?;
            return Ok(());
        };
        state::set_data(
            ctx,
            user_id,
            "pending_time_plan_duration",
            duration_days.to_string(),
        )
        .await;
        state::set_step(ctx, user_id, &format!("add_time_plan_price:{panel_code}")).await;
        event
            .respond(tr(
                "admin_panels.time_plan_price_prompt",
                &[("days", &duration_days)],
            ))
            .buttons(row(
                tr("common.back", &[]),
                format!("panel_time_plans:{panel_code}"),
            ))
            .await?;
        return Ok(());
    }

    if step_str.starts_with("add_time_plan_price:") && has_msg {
        let panel_code = step_part(step_str, 1)?;
        let Some(price) = digits_value(&normalize_price(&msg)) else {
            event.respond(tr("admin_panels.price_not_a_number", &[])).await?;
            return Ok(());
        };
        let duration_raw = value_text(&state::get_data(ctx, user_id, "pending_time_plan_duration").await)
            .filter(|text| !text.is_empty());
        let Some(duration_raw) = duration_raw else {
            event.respond(tr("admin_panels.duration_missing", &[])).await?;
            state::set_step(ctx, user_id, "panel").await;
            return Ok(());
        };
        let duration_days: i64 = duration_raw
            .trim()
            .parse()
            .with_context(|| format!("invalid literal for int(): '{duration_raw}'"))?;
        let saved = mutate_panel_feature_settings(ctx, panel_code, |settings| {
            add_time_plan_to_feature_settings(settings, duration_days, price);
        })
        .await?;
        if saved {
            state::delete_data(ctx, user_id, "pending_time_plan_duration").await;
            state::set_step(ctx, user_id, "panel").await;
            event
                .respond(tr(
                    "admin_panels.time_plan_added",
                    &[("days", &duration_days), ("price", &fmt_int_commas(price))],
                ))
                .buttons(row(
                    tr("common.back", &[]),
                    format!("panel_time_plans:{panel_code}"),
                ))
                .await?;
            if let Some(panel) = load_panel(ctx, panel_code).await? {
                send(&event, panel_time_plans_admin_text(&panel))
                    .buttons(build_panel_time_plans_admin_buttons(&panel))
                    .await?;
            }
        } else {
            event.respond(tr("admin_panels.plan_save_failed", &[])).await?;
        }
        return Ok(());
    }

    if step_str.starts_with("edit_volume_plan_storage:") && has_msg {
        let panel_code = step_part(step_str, 1)?;
        let plan_id = step_part(step_str, 2)?;
        let Some(storage_gb) = py_float(&msg) else {
            event.respond(tr("admin_panels.numbers_only", &[])).await?;
            return Ok(());
        };
        if storage_gb <= 0.0 {
            event.respond(tr("admin_panels.volume_not_positive", &[])).await?;
            return Ok(());
        }
        let update = PlanUpdate {
            value: Some(json!(storage_gb)),
            ..PlanUpdate::default()
        };
        edit_volume_plan_and_show(&event, panel_code, plan_id, update).await?;
        return Ok(());
    }

    if step_str.starts_with("edit_volume_plan_price:") && has_msg {
        let panel_code = step_part(step_str, 1)?;
        let plan_id = step_part(step_str, 2)?;
        let Some(price) = digits_value(&normalize_price(&msg)) else {
            event.respond(tr("admin_panels.price_not_a_number", &[])).await?;
            return Ok(());
        };
        let update = PlanUpdate {
            price: Some(price),
            ..PlanUpdate::default()
        };
        edit_volume_plan_and_show(&event, panel_code, plan_id, update).await?;
        return Ok(());
    }

    if step_str.starts_with("edit_time_plan_duration:") && has_msg {
        let panel_code = step_part(step_str, 1)?;
        let plan_id = step_part(step_str, 2)?;
        let Some(duration_days) = digits_value(&msg).filter(|days| *days > 0) else {
            event.respond(tr("admin_panels.days_not_a_number", &[])).await?;
            return Ok(());
        };
        let update = PlanUpdate {
            value: Some(json!(duration_days)),
            ..PlanUpdate::default()
        };
        edit_time_plan_and_show(&event, panel_code, plan_id, update).await?;
        return Ok(());
    }

    if step_str.starts_with("edit_time_plan_price:") && has_msg {
        let panel_code = step_part(step_str, 1)?;
        let plan_id = step_part(step_str, 2)?;
        let Some(price) = digits_value(&normalize_price(&msg)) else {
            event.respond(tr("admin_panels.price_not_a_number", &[])).await?;
            return Ok(());
        };
        let update = PlanUpdate {
            price: Some(price),
            ..PlanUpdate::default()
        };
        edit_time_plan_and_show(&event, panel_code, plan_id, update).await?;
        return Ok(());
    }

    if step_str.starts_with("edit_volume_plan_display:") && has_msg {
        let panel_code = step_part(step_str, 1)?;
        let plan_id = step_part(step_str, 2)?;
        let display_text = if msg.trim().to_lowercase() == "/skip" {
            String::new()
        } else {
            msg.trim().to_string()
        };
        let saved = mutate_panel_feature_settings(ctx, panel_code, |settings| {
            update_volume_plan_in_feature_settings(
                settings,
                plan_id,
                PlanUpdate {
                    display_button_text: Some(display_text),
                    ..PlanUpdate::default()
                },
            );
        })
        .await?;
        if !saved {
            event.respond(tr("admin_panels.save_failed", &[])).await?;
            return Ok(());
        }
        let panel = load_panel(ctx, panel_code).await?.context("panel not found")?;
        let plan = get_panel_volume_plan(&panel, plan_id).context("plan not found")?;
        let body = tr(
            "admin_panels.plan_text_saved",
            &[("details", &volume_plan_display_config_text(&panel, &plan))],
        );
        let config_buttons = create_volume_plan_display_config_submenu(panel_code, plan_id);
        edit_or_respond(&event, "edit_volume_plan_display_msg_id", body, config_buttons).await?;
        state::delete_data(ctx, user_id, "edit_volume_plan_display_msg_id").await;
        state::set_step(ctx, user_id, "panel").await;
        return stop_propagation();
    }

    if step_str.starts_with("edit_time_plan_display:") && has_msg {
        let panel_code = step_part(step_str, 1)?;
        let plan_id = step_part(step_str, 2)?;
        let display_text = if msg.trim().to_lowercase() == "/skip" {
            String::new()
        } else {
            msg.trim().to_string()
        };
        let saved = mutate_panel_feature_settings(ctx, panel_code, |settings| {
            update_time_plan_in_feature_settings(
                settings,
                plan_id,
                PlanUpdate {
                    display_button_text: Some(display_text),
                    ..PlanUpdate::default()
                },
            );
        })
        .await?;
        if !saved {
            event.respond(tr("admin_panels.save_failed", &[])).await?;
            return Ok(());
        }
        let panel = load_panel(ctx, panel_code).await?.context("panel not found")?;
        let plan = get_panel_time_plan(&panel, plan_id).context("plan not found")?;
        let body = tr(
            "admin_panels.plan_text_saved",
            &[("details", &time_plan_display_config_text(&panel, &plan))],
        );
        let config_buttons = create_time_plan_display_config_submenu(panel_code, plan_id);
        edit_or_respond(&event, "edit_time_plan_display_msg_id", body, config_buttons).await?;
        state::delete_data(ctx, user_id, "edit_time_plan_display_msg_id").await;
        state::set_step(ctx, user_id, "panel").await;
        return stop_propagation();
    }

    if (step_str == "volume_plan_set_icon" || step_str == "time_plan_set_icon") && has_msg {
        let is_volume = step_str == "volume_plan_set_icon";
        let prefix = if is_volume { "volume" } else { "time" };
        let code_key = format!("{prefix}_plan_icon_panel_code");
        let plan_key = format!("{prefix}_plan_icon_plan_id");
        let panel_code = parse_stored_id(&state::get_data(ctx, user_id, &code_key).await);
        let plan_id = parse_stored_id(&state::get_data(ctx, user_id, &plan_key).await);
        let (Some(panel_code), Some(plan_id)) = (panel_code, plan_id) else {
            event.respond(tr("admin_panels.invalid_plan", &[])).await?;
            state::set_step(ctx, user_id, "panel").await;
            return Ok(());
        };
        let update = if msg.trim().to_lowercase() == "/skip" {
            PlanUpdate {
                clear_button_icon: true,
                ..PlanUpdate::default()
            }
        } else {
            let Some(icon_id) =
                extract_custom_emoji_document_id(event.text(), event.entities(), event.media())
            else {
                event
                    .respond(tr("admin_panels.premium_emoji_only", &[]))
                    .buttons(row(
                        tr("common.back", &[]),
                        format!("edit_{prefix}_plan_display:{panel_code}:{plan_id}"),
                    ))
                    .await?;
                return stop_propagation();
            };
            PlanUpdate {
                button_icon: Some(icon_id),
                ..PlanUpdate::default()
            }
        };
        let saved = mutate_panel_feature_settings(ctx, panel_code, |settings| {
            if is_volume {
                update_volume_plan_in_feature_settings(settings, plan_id, update);
            } else {
                update_time_plan_in_feature_settings(settings, plan_id, update);
            }
        })
        .await?;
        state::delete_data(ctx, user_id, &code_key).await;
        state::delete_data(ctx, user_id, &plan_key).await;
        state::set_step(ctx, user_id, "panel").await;
        let panel = load_panel(ctx, panel_code).await?.context("panel not found")?;
        let status = if saved {
            tr("admin_panels.icon_saved", &[])
        } else {
            tr("admin_panels.save_failed", &[])
        };
        let (config_text, buttons) = if is_volume {
            let plan = get_panel_volume_plan(&panel, plan_id).context("plan not found")?;
            (
                volume_plan_display_config_text(&panel, &plan),
                create_volume_plan_display_config_submenu(panel_code, plan_id),
            )
        } else {
            let plan = get_panel_time_plan(&panel, plan_id).context("plan not found")?;
            (
                time_plan_display_config_text(&panel, &plan),
                create_time_plan_display_config_submenu(panel_code, plan_id),
            )
        };
        event
            .respond(format!("{status}\n\n{config_text}"))
            .buttons(buttons)
            .await?;
        return stop_propagation();
    }

    if step_str == "panel_display_set_icon" && has_msg {
        let panel_code = parse_stored_id(&state::get_data(ctx, user_id, "panel_display_panel_code").await);
        let Some(panel_code) = panel_code else {
            event.respond(tr("admin_panels.invalid_panel", &[])).await?;
            state::set_step(ctx, user_id, "panel").await;
            return Ok(());
        };
        let Some(panel) = load_panel(ctx, panel_code).await? else {
            event.respond(tr("admin_panels.panel_not_found_dot", &[])).await?;
            state::set_step(ctx, user_id, "panel").await;
            return Ok(());
        };
        let key = panel_display_keyboard_key(panel_code);
        let saved = if msg.trim().to_lowercase() == "/skip" {
            ensure_panel_display_record(&ctx.app.db, &panel).await;
            keyboards_repo::set_button(
                &ctx.app.db,
                &key,
                keyboards_repo::ButtonUpdate {
                    clear_icon: true,
                    ..Default::default()
                },
            )
            .await
        } else {
            let Some(icon_id) =
                extract_custom_emoji_document_id(event.text(), event.entities(), event.media())
            else {
                event
                    .respond(tr("admin_panels.premium_emoji_only", &[]))
                    .buttons(row(
                        tr("common.back", &[]),
                        format!("edit_panel_display:{panel_code}"),
                    ))
                    .await?;
                return stop_propagation();
            };
            ensure_panel_display_record(&ctx.app.db, &panel).await;
            keyboards_repo::set_button(
                &ctx.app.db,
                &key,
                keyboards_repo::ButtonUpdate {
                    button_icon: Some(icon_id),
                    ..Default::default()
                },
            )
            .await
        };
        state::delete_data(ctx, user_id, "panel_display_panel_code").await;
        state::set_step(ctx, user_id, "panel").await;
        let button = keyboards_repo::get_button(&ctx.app.db, &key).await;
        let status = if saved {
            tr("admin_panels.icon_saved", &[])
        } else {
            tr("admin_panels.save_failed", &[])
        };
        event
            .respond(format!(
                "{status}\n\n{}",
                panel_display_config_text(&panel, button.as_ref())
            ))
            .buttons(create_panel_display_config_submenu(panel_code))
            .await?;
        return stop_propagation();
    }

    if step_str == "test_volume" && has_msg {
        let Some(volume) = py_float(&msg) else {
            event
                .respond(tr("admin_panels.trial_volume_not_a_number", &[]))
                .await?;
            return Ok(());
        };
        if volume <= 0.0 {
            event
                .respond(tr("admin_panels.trial_volume_not_positive", &[]))
                .await?;
            return Ok(());
        }
        let panel_code = stored_int(&state::get_data(ctx, user_id, "test_volume").await)?;
        if load_panel(ctx, panel_code).await?.is_none() {
            event.respond(tr("admin_panels.panel_not_found", &[])).await?;
            return Ok(());
        }
        panels_repo::update_panel(&ctx.app.db, panel_code, vec![("test_volume_gb", json!(volume))]).await?;
        event
            .respond(tr(
                "admin_panels.trial_volume_changed",
                &[("volume", &convert_storage(PyNum::Float(volume), None, None, true))],
            ))
            .await?;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "panel").await;
        let panel = load_panel(ctx, panel_code).await?.context("panel not found")?;
        let (text, buttons) = build_panel_test_settings_content(ctx, &panel).await?;
        event.respond(text).html().buttons(buttons).await?;
        return Ok(());
    }

    if step_str == "test_duration" && has_msg {
        let Some(duration) = digits_value(&msg) else {
            event
                .respond(tr("admin_panels.trial_days_not_a_number", &[]))
                .await?;
            return Ok(());
        };
        if duration <= 0 {
            event
                .respond(tr("admin_panels.trial_days_not_positive", &[]))
                .await?;
            return Ok(());
        }
        let panel_code = stored_int(&state::get_data(ctx, user_id, "test_duration").await)?;
        if load_panel(ctx, panel_code).await?.is_none() {
            event.respond(tr("admin_panels.panel_not_found", &[])).await?;
            return Ok(());
        }
        panels_repo::update_panel(
            &ctx.app.db,
            panel_code,
            vec![("test_duration_days", json!(duration))],
        )
        .await?;
        event
            .respond(tr("admin_panels.trial_days_changed", &[("days", &duration)]))
            .await?;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "panel").await;
        let panel = load_panel(ctx, panel_code).await?.context("panel not found")?;
        let (text, buttons) = build_panel_test_settings_content(ctx, &panel).await?;
        event.respond(text).html().buttons(buttons).await?;
        return Ok(());
    }

    if step_str == "expired_grace_days" && has_msg {
        let Some(grace_days) = digits_value(&msg)
            .filter(|days| (MIN_EXPIRED_GRACE_DAYS..=MAX_EXPIRED_GRACE_DAYS).contains(days))
        else {
            event
                .respond(tr(
                    "admin_panels.grace_days_out_of_range",
                    &[("min", &MIN_EXPIRED_GRACE_DAYS), ("max", &MAX_EXPIRED_GRACE_DAYS)],
                ))
                .await?;
            return Ok(());
        };
        let panel_code = stored_int(&state::get_data(ctx, user_id, "expired_grace_days").await)?;
        if load_panel(ctx, panel_code).await?.is_none() {
            event.respond(tr("admin_panels.panel_not_found", &[])).await?;
            return Ok(());
        }
        panels_repo::update_panel(
            &ctx.app.db,
            panel_code,
            vec![("expired_grace_days", json!(grace_days))],
        )
        .await?;
        event
            .respond(tr("admin_panels.grace_days_changed", &[("days", &grace_days)]))
            .await?;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "panel").await;
        let panel = load_panel(ctx, panel_code).await?.context("panel not found")?;
        let (text, buttons) = build_panel_expired_delete_content(&panel);
        event.respond(text).html().buttons(buttons).await?;
        return Ok(());
    }

    if step_str == "waiting_single_config_links" && has_msg {
        let panel_code = value_text(&state::get_data(ctx, user_id, "single_config_links_panel_code").await)
            .filter(|text| !text.is_empty());
        let Some(panel_code) = panel_code else {
            event.respond(tr("admin_panels.panel_info_missing", &[])).await?;
            state::set_step(ctx, user_id, "Menu_panels").await;
            return Ok(());
        };
        let mut selection = msg.trim().to_string();
        if ["0", "none", "off", "disable"].contains(&selection.to_lowercase().as_str())
            || is_text("common.off", &selection)
        {
            selection = String::new();
        } else if parse_single_config_link_indexes(&selection).is_some_and(|items| items.is_empty()) {
            event
                .respond(tr("admin_panels.link_indexes_invalid", &[]))
                .await?;
            return Ok(());
        }
        let panel_code: i64 = panel_code
            .trim()
            .parse()
            .with_context(|| format!("invalid literal for int(): '{panel_code}'"))?;
        panels_repo::update_panel(
            &ctx.app.db,
            panel_code,
            vec![("single_config_link_indexes", json!(selection))],
        )
        .await?;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "Menu_panels").await;
        let status = summarize_single_config_link_selection(&selection);
        event
            .respond(tr("admin_panels.single_links_saved", &[("current", &status)]))
            .buttons(row(
                tr("common.back_to_panel", &[]),
                format!("panel_info:{panel_code}"),
            ))
            .await?;
        return Ok(());
    }

    if step_str == "waiting_user_limit" && has_msg {
        let Some(user_limit) = digits_value(&msg).filter(|limit| *limit > 0) else {
            event
                .respond(tr("admin_panels.positive_integer_only", &[]))
                .await?;
            return Ok(());
        };
        let panel_code = stored(&state::get_data(ctx, user_id, "panel_user_limit_code").await);
        panels_repo::update_panel(
            &ctx.app.db,
            panel_code.as_str(),
            vec![("user_limit", json!(user_limit))],
        )
        .await?;
        let panel = panels_repo::get_panel_by_code(&ctx.app.db, panel_code.as_str())
            .await?
            .context("panel not found")?;
        let current_services = panels_repo::count_panel_users(&ctx.app.db, panel_code.as_str()).await?;
        event
            .respond(tr(
                "admin_panels.config_limit_saved",
                &[
                    ("name", &panel.name),
                    ("count", &current_services),
                    ("limit", &user_limit),
                ],
            ))
            .buttons(vec![
                vec![InlineButton::inline(
                    tr("common.back_to_panel", &[]),
                    format!("panel_info:{panel_code}"),
                )],
                vec![InlineButton::inline(
                    tr("admin_panels.panel_list_button", &[]),
                    "backPanel_list",
                )],
            ])
            .await?;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "Menu_panels").await;
        return Ok(());
    }

    if (step_str == "waiting_custom_buy_price_gb" || step_str == "waiting_custom_buy_price_day") && has_msg {
        let Some(price_value) = digits_value(&normalize_price(&msg)) else {
            event.respond(tr("admin_panels.rate_not_a_number", &[])).await?;
            return Ok(());
        };
        let panel_code = value_text(&state::get_data(ctx, user_id, "panel_custom_buy_code").await)
            .filter(|text| !text.is_empty());
        let Some(panel_code) = panel_code else {
            event.respond(tr("admin_panels.panel_info_missing", &[])).await?;
            state::set_step(ctx, user_id, "Menu_panels").await;
            return Ok(());
        };
        let is_gb = step_str == "waiting_custom_buy_price_gb";
        let label = if is_gb {
            tr("admin_panels.rate_per_gb", &[])
        } else {
            tr("admin_panels.rate_per_day", &[])
        };
        let code: i64 = panel_code
            .trim()
            .parse()
            .with_context(|| format!("invalid literal for int(): '{panel_code}'"))?;
        let saved = mutate_panel_feature_settings(ctx, code, |settings| {
            let field = if is_gb {
                CustomBuyField::PricePerGb(price_value)
            } else {
                CustomBuyField::PricePerDay(price_value)
            };
            update_custom_buy_in_feature_settings(settings, field);
        })
        .await?;
        if !saved {
            event
                .respond(tr("admin_panels.settings_save_failed", &[]))
                .await?;
            state::set_step(ctx, user_id, "Menu_panels").await;
            return Ok(());
        }
        let panel = load_panel(ctx, code).await?;
        event
            .respond(tr(
                "admin_panels.rate_saved",
                &[
                    (
                        "name",
                        &panel.map_or_else(|| panel_code.clone(), |panel| panel.name),
                    ),
                    ("unit", &label),
                    ("price", &fmt_int_commas(price_value)),
                ],
            ))
            .buttons(vec![
                vec![InlineButton::inline(
                    tr("admin_panels.back_to_custom_buy_button", &[]),
                    format!("panel_custom_buy:{panel_code}"),
                )],
                vec![InlineButton::inline(
                    tr("admin_panels.panel_list_button", &[]),
                    "backPanel_list",
                )],
            ])
            .await?;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "Menu_panels").await;
        return Ok(());
    }

    if step_str == "waiting_reseller_capacity_price" && has_msg {
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "Menu_panels").await;
        event.respond(tr("admin_panels.extra_users_moved", &[])).await?;
        return Ok(());
    }

    if step_str == STEP_WAITING_LOCATIONS && has_msg {
        let panel_code = value_text(&state::get_data(ctx, user_id, LOCATIONS_PANEL_KEY).await)
            .filter(|text| !text.is_empty());
        let panel = match panel_code {
            Some(code) => {
                let code: i64 = code
                    .trim()
                    .parse()
                    .with_context(|| format!("invalid literal for int(): '{code}'"))?;
                load_panel(ctx, code).await?
            }
            None => None,
        };
        let Some(panel) = panel else {
            event.respond(tr("admin_panels.panel_gone", &[])).await?;
            state::set_step(ctx, user_id, "Menu_panels").await;
            return Ok(());
        };
        if let Some(error) = validate_locations_text(&msg) {
            event.respond(format!("❌ {error}")).await?;
            return Ok(());
        }
        if !save_manual_locations_text(ctx, panel.code, &msg).await {
            event
                .respond(tr("admin_panels.locations_save_failed", &[]))
                .await?;
            return Ok(());
        }
        state::delete_data(ctx, user_id, LOCATIONS_PANEL_KEY).await;
        state::set_step(ctx, user_id, "Menu_panels").await;
        let (text, buttons) = build_locations_view(ctx, &panel).await;
        event
            .respond(tr("admin_panels.locations_text_saved", &[("menu", &text)]))
            .buttons(buttons)
            .html()
            .await?;
        return Ok(());
    }

    if step_str == "waiting_custom_node_prefix" && has_msg {
        let panel_code = value_text(&state::get_data(ctx, user_id, "panel_node_prefix_panel_code").await)
            .filter(|text| !text.is_empty());
        let Some(panel_code) = panel_code else {
            event.respond(tr("admin_panels.panel_info_missing", &[])).await?;
            state::set_step(ctx, user_id, "start").await;
            return Ok(());
        };
        let custom_prefix = msg.trim().to_string();
        if let Some(error) = validate_node_prefix(&custom_prefix) {
            event.respond(format!("❌ {error}")).await?;
            return Ok(());
        }
        let Some(panel) = panels_repo::get_panel_by_code(&ctx.app.db, panel_code.as_str()).await? else {
            event.respond(tr("admin_panels.panel_not_found", &[])).await?;
            state::set_step(ctx, user_id, "start").await;
            return Ok(());
        };
        let mut current_prefixes = panel_node_prefixes(&panel);
        if current_prefixes.contains(&custom_prefix) {
            event
                .respond(tr("admin_panels.prefix_exists", &[("prefix", &custom_prefix)]))
                .await?;
            return Ok(());
        }
        current_prefixes.push(custom_prefix.clone());
        panels_repo::update_panel(
            &ctx.app.db,
            panel_code.as_str(),
            vec![("node_prefixes", json!(current_prefixes.join(",")))],
        )
        .await?;
        event
            .respond(tr(
                "admin_panels.prefix_added",
                &[("prefix", &custom_prefix), ("name", &panel.name)],
            ))
            .buttons(vec![
                vec![InlineButton::inline(
                    tr("admin_panels.back_to_prefixes_button", &[]),
                    format!("panel_node_prefixes:{panel_code}"),
                )],
                vec![InlineButton::inline(
                    tr("admin_panels.panel_list_button", &[]),
                    "backPanel_list",
                )],
            ])
            .await?;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "Menu_panels").await;
        return Ok(());
    }

    Ok(())
}

fn stored_int(value: &Value) -> anyhow::Result<i64> {
    let text = stored(value);
    text.trim()
        .parse()
        .with_context(|| format!("invalid literal for int() with base 10: '{text}'"))
}

async fn send_add_group_selection(event: &MessageEvent, groups: GroupList) {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    cache_panel_groups("add", user_id, &groups, None);
    state::set_data(ctx, user_id, "panel_add_groups_list", groups_to_value(&groups)).await;
    state::set_data(ctx, user_id, "panel_selected_groups", Value::Array(Vec::new())).await;
    let kind = get_add_panel_type(ctx, user_id).await;
    let message = build_add_panel_group_message(kind, &groups, &[]);
    let buttons = build_group_selection_buttons(
        &groups,
        &[],
        |gid| format!("panel_add_group_toggle:{gid}"),
        "panel_add_group_confirm",
        "panel_add_group_cancel",
        Some("panel_add_group_select_all"),
    );
    if let Err(err) = send(event, message).buttons(buttons).await {
        tracing::error!("Add panel group selection send failed: {err}");
    }
}

async fn report_add_panel_error(event: &MessageEvent, err: &PanelError) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    event.respond(panel_api_error_text(err)).await?;
    state::clear_user(ctx, user_id).await;
    state::set_step(ctx, user_id, "panel").await;
    tracing::error!("Add panel error: {err}");
    Ok(())
}

async fn edit_or_respond(
    event: &MessageEvent,
    msg_key: &str,
    body: String,
    buttons: InlineRows,
) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    match parse_stored_id(&state::get_data(ctx, user_id, msg_key).await) {
        Some(message_id) => {
            let _ = EditBuilder::new(
                event.client().clone(),
                EditTarget {
                    chat_id: user_id,
                    message_id: message_id as i32,
                },
                Some(body),
            )
            .buttons(buttons)
            .await;
        }
        None => {
            event.respond(body).buttons(buttons).await?;
        }
    }
    Ok(())
}

async fn edit_volume_plan_and_show(
    event: &MessageEvent,
    panel_code: i64,
    plan_id: i64,
    update: PlanUpdate,
) -> HandlerResult {
    let ctx = event.ctx();
    let saved = mutate_panel_feature_settings(ctx, panel_code, |settings| {
        update_volume_plan_in_feature_settings(settings, plan_id, update);
    })
    .await?;
    if !saved {
        event.respond(tr("admin_panels.save_failed", &[])).await?;
        return Ok(());
    }
    state::set_step(ctx, event.sender_id(), "panel").await;
    if let Some(panel) = load_panel(ctx, panel_code).await?
        && let Some(plan) = get_panel_volume_plan(&panel, plan_id)
    {
        event
            .respond(panel_volume_plan_info_text(&panel, &plan))
            .buttons(build_panel_volume_plan_info_buttons(panel_code, plan_id))
            .await?;
    }
    Ok(())
}

async fn edit_time_plan_and_show(
    event: &MessageEvent,
    panel_code: i64,
    plan_id: i64,
    update: PlanUpdate,
) -> HandlerResult {
    let ctx = event.ctx();
    let saved = mutate_panel_feature_settings(ctx, panel_code, |settings| {
        update_time_plan_in_feature_settings(settings, plan_id, update);
    })
    .await?;
    if !saved {
        event.respond(tr("admin_panels.save_failed", &[])).await?;
        return Ok(());
    }
    state::set_step(ctx, event.sender_id(), "panel").await;
    if let Some(panel) = load_panel(ctx, panel_code).await?
        && let Some(plan) = get_panel_time_plan(&panel, plan_id)
    {
        event
            .respond(panel_time_plan_info_text(&panel, &plan))
            .buttons(build_panel_time_plan_info_buttons(panel_code, plan_id))
            .await?;
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .func_sync(move |event| admins.contains(&event.sender_id()) && event.is_private()),
        panel_admin_message_handler,
    )?;
    Ok(())
}
