use anyhow::Context;
use pgb_core::i18n::tr;
use pgb_domain::models::Panels;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{keyboards as keyboards_repo, panels as panels_repo, settings as settings_repo};
use pgb_panel::{PanelError, PanelType};
use pgb_services::Ctx;
use pgb_services::billing::panel_tools::{
    panel_renew_time_add_mode, panel_renew_volume_remaining_mode, panel_webhook_notifications_enabled,
};
use pgb_services::lifecycle::{
    MAX_EXPIRED_GRACE_DAYS, MIN_EXPIRED_GRACE_DAYS, panel_expired_auto_delete_enabled,
};
use pgb_services::panels::auth::missing_permissions_text;
use pgb_services::panels::custom_buy::panel_custom_buy_settings;
use pgb_services::panels::feature_settings::{
    LOCATIONS_MODE_MANUAL, LOCATIONS_MODES, NODE_PREFIX_MAX_LENGTH, PlanUpdate,
    delete_time_plan_from_feature_settings, delete_volume_plan_from_feature_settings,
    get_manual_locations_text, panel_reseller_button_settings, panel_single_config_link_indexes,
    save_manual_locations_text, summarize_single_config_link_selection, toggle_custom_buy_enabled,
    toggle_panel_reseller_button_setting, toggle_panel_sales_setting, update_time_plan_in_feature_settings,
    update_volume_plan_in_feature_settings,
};
use pgb_services::panels::groups::{
    CreatePanelError, GroupList, build_add_panel_group_message, build_change_panel_group_message,
    cache_panel_groups, clear_cached_panel_groups, create_panel_with_group, fetch_panel_groups,
    get_add_panel_groups_from_redis, get_add_panel_type, get_cached_panel_groups, serialize_group_ids,
    step_data_to_group_ids, summarize_selected_groups,
};
use pgb_services::panels::webhooks::has_own_webhook;
use pgb_services::reseller::plan_rules::panel_reseller_sale_flag;
use pgb_services::subscriptions::links::resolve_subscription_link_mode;
use pgb_services::webapp::panel_settings::{
    get_panel_time_plan, get_panel_volume_plan, panel_button_enabled, panel_default_group_ids,
    panel_display_mode, panel_node_prefixes, panel_show_prefixes_in_locations,
};
use serde_json::{Map, Value, json};

use super::config_import_view::{approve_config_import, show_config_import, stop_config_import};
use super::locations_view::{
    build_locations_view, build_node_prefixes_view, locations_edit_prompt, resolve_prefix_token,
};
use super::service::{
    build_group_selection_buttons, build_panel_expired_delete_content, build_panel_summary_block,
    build_panel_test_settings_content, change_url_prompt, display_panels, ignore_not_modified,
    legacy_info_string, load_panel, mutate_panel_feature_settings, py_bool, resolve_panel_server_status,
    show_panel_custom_buy_menu, show_panel_ms_buttons_menu, show_panel_reseller_capacity_menu,
    show_panel_time_plans_menu, show_panel_volume_plans_menu, token_prompt, update_panel,
    update_panel_buttons, url_prompt, value_text,
};
use super::states::{LOCATIONS_PANEL_KEY, PANEL_ADMIN_EXACT, PANEL_ADMIN_PREFIXES, STEP_WAITING_LOCATIONS};
use super::webhook_view::show_webhook_setup;
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult};
use crate::keyboards::admin::panel_xui_buttons;
use crate::keyboards::registry::style_label;
use crate::keyboards::{InlineButton, InlineRows};
use crate::plugins::PluginContext;
use crate::shared::keyboards::panel_buttons::{
    PANEL_MS_BUTTON_TOGGLES, PANEL_MS_RESELLER_BUTTON_TOGGLES, build_panel_time_plan_info_buttons,
    build_panel_volume_plan_info_buttons, create_panel_display_config_submenu,
    create_time_plan_display_config_submenu, create_volume_plan_display_config_submenu,
    default_time_upgrade_button_text, default_volume_upgrade_button_text, ensure_panel_display_record,
    panel_display_config_text, panel_display_keyboard_key, panel_time_plan_info_text,
    panel_volume_plan_info_text, time_plan_display_config_text, volume_plan_display_config_text,
};
use crate::shared::messages::panel_settings_help::{
    build_panel_settings_help_buttons, build_panel_settings_help_text,
};
use crate::state;

fn row(label: impl Into<String>, data: impl Into<String>) -> InlineRows {
    vec![vec![InlineButton::inline(label, data.into())]]
}

fn parts(data: &str) -> Vec<&str> {
    data.split(':').collect()
}

fn int_at(parts: &[&str], index: usize) -> anyhow::Result<i64> {
    let raw = parts
        .get(index)
        .with_context(|| format!("list index out of range: {}", parts.join(":")))?;
    raw.trim()
        .parse()
        .with_context(|| format!("invalid literal for int() with base 10: '{raw}'"))
}

fn exact<'a, const N: usize>(parts: &[&'a str]) -> anyhow::Result<[&'a str; N]> {
    <[&str; N]>::try_from(parts).map_err(|_| {
        anyhow::anyhow!(
            "expected {N} values to unpack, got {}: {}",
            parts.len(),
            parts.join(":")
        )
    })
}

fn admin_callback_filter(admins: &[i64], event: &CallbackEvent) -> bool {
    if !admins.contains(&event.sender_id()) {
        return false;
    }
    let Ok(data) = std::str::from_utf8(event.data()) else {
        return false;
    };
    PANEL_ADMIN_EXACT.contains(&data) || PANEL_ADMIN_PREFIXES.iter().any(|prefix| data.starts_with(prefix))
}

async fn alert(event: &CallbackEvent, text: impl Into<String>) -> HandlerResult {
    event.answer_alert(text).await?;
    Ok(())
}

async fn toast(event: &CallbackEvent, text: impl Into<String>) -> HandlerResult {
    event.answer_text(text).await?;
    Ok(())
}

fn status_text(enabled: bool) -> String {
    if enabled {
        tr("admin_panels.status_active", &[])
    } else {
        tr("admin_panels.status_inactive", &[])
    }
}

fn panel_test_enabled(panel: Option<&Panels>) -> bool {
    panel.is_some_and(|panel| {
        panel.enable.unwrap_or(false)
            && panel
                .test_settings
                .get("enabled")
                .is_some_and(pgb_services::payments::support::truthy)
    })
}

async fn panel_or_alert(event: &CallbackEvent, code: i64, message: &str) -> anyhow::Result<Option<Panels>> {
    let panel = load_panel(event.ctx(), code).await?;
    if panel.is_none() {
        alert(event, message).await?;
    }
    Ok(panel)
}

async fn set_step(event: &CallbackEvent, step: &str) {
    state::set_step(event.ctx(), event.sender_id(), step).await;
}

async fn set_data(event: &CallbackEvent, key: &str, value: impl Into<Value>) {
    state::set_data(event.ctx(), event.sender_id(), key, value).await;
}

async fn panel_admin_callback_handler(event: CallbackEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let data = event.data_str();
    let parts = parts(&data);
    let name = parts.first().copied().unwrap_or_default();
    let ctx = event.ctx().clone();
    let ctx = &ctx;
    let ev = &event;
    let user_id = event.sender_id();

    match name {
        "panel_info" => {
            let code = int_at(&parts, 1)?;
            match load_panel(ctx, code).await? {
                Some(panel) => {
                    let info = build_panel_summary_block(&panel);
                    let status = resolve_panel_server_status(ctx, &panel).await;
                    update_panel_buttons(ev, &panel, &info, &status).await?;
                    toast(
                        ev,
                        tr("admin_panels.details_loading", &[("url", &panel.base_url)]),
                    )
                    .await?;
                    set_step(ev, "ToPanel").await;
                }
                None => toast(ev, tr("admin_panels.panel_not_found_plain", &[])).await?,
            }
        }
        "edit_panel_display" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) =
                panel_or_alert(ev, code, &tr("admin_panels.panel_not_found_plain", &[])).await?
            else {
                return Ok(());
            };
            let button = keyboards_repo::get_button(&ctx.app.db, &panel_display_keyboard_key(code)).await;
            set_data(ev, "edit_panel_display_msg_id", ev.message_id().to_string()).await;
            ev.edit(panel_display_config_text(&panel, button.as_ref()))
                .buttons(create_panel_display_config_submenu(code))
                .await?;
        }
        "panel_display_edit_text" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) =
                panel_or_alert(ev, code, &tr("admin_panels.panel_not_found_plain", &[])).await?
            else {
                return Ok(());
            };
            let button = keyboards_repo::get_button(&ctx.app.db, &panel_display_keyboard_key(code)).await;
            let current = match &button {
                Some(button) if !button.button_text.is_empty() => button.button_text.clone(),
                _ => panel.name.clone(),
            };
            set_step(ev, &format!("edit_panel_display:{code}")).await;
            set_data(ev, "edit_panel_display_msg_id", ev.message_id().to_string()).await;
            ev.edit(tr("admin_panels.display_text_prompt", &[("current", &current)]))
                .buttons(row(tr("common.back", &[]), format!("edit_panel_display:{code}")))
                .html()
                .await?;
        }
        "panel_display_color" => {
            if parts.len() < 3 {
                return alert(ev, tr("admin_panels.bad_request", &[])).await;
            }
            let code = int_at(&parts, 1)?;
            let style_val = parts[2];
            let Some(panel) =
                panel_or_alert(ev, code, &tr("admin_panels.panel_not_found_plain", &[])).await?
            else {
                return Ok(());
            };
            let key = panel_display_keyboard_key(code);
            ensure_panel_display_record(&ctx.app.db, &panel).await;
            let style = if style_val == "none" { "" } else { style_val };
            keyboards_repo::set_button(
                &ctx.app.db,
                &key,
                keyboards_repo::ButtonUpdate {
                    button_style: Some(style),
                    ..Default::default()
                },
            )
            .await;
            toast(
                ev,
                if style_val == "none" {
                    tr("admin_panels.color_cleared", &[])
                } else {
                    tr("admin_panels.color_saved", &[])
                },
            )
            .await?;
            let button = keyboards_repo::get_button(&ctx.app.db, &key).await;
            ignore_not_modified(
                ev.edit(panel_display_config_text(&panel, button.as_ref()))
                    .buttons(create_panel_display_config_submenu(code))
                    .await,
            )?;
        }
        "panel_display_icon_clear" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) =
                panel_or_alert(ev, code, &tr("admin_panels.panel_not_found_plain", &[])).await?
            else {
                return Ok(());
            };
            let key = panel_display_keyboard_key(code);
            ensure_panel_display_record(&ctx.app.db, &panel).await;
            keyboards_repo::set_button(
                &ctx.app.db,
                &key,
                keyboards_repo::ButtonUpdate {
                    clear_icon: true,
                    ..Default::default()
                },
            )
            .await;
            toast(ev, tr("admin_panels.icon_cleared", &[])).await?;
            let button = keyboards_repo::get_button(&ctx.app.db, &key).await;
            ignore_not_modified(
                ev.edit(panel_display_config_text(&panel, button.as_ref()))
                    .buttons(create_panel_display_config_submenu(code))
                    .await,
            )?;
        }
        "panel_display_icon" => {
            let code = int_at(&parts, 1)?;
            set_data(ev, "panel_display_panel_code", code.to_string()).await;
            set_step(ev, "panel_display_set_icon").await;
            ev.edit(tr("admin_panels.premium_emoji_prompt", &[]))
                .buttons(row(tr("common.back", &[]), format!("edit_panel_display:{code}")))
                .await?;
        }
        "panel_display_reset" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) =
                panel_or_alert(ev, code, &tr("admin_panels.panel_not_found_plain", &[])).await?
            else {
                return Ok(());
            };
            keyboards_repo::delete_button(&ctx.app.db, &panel_display_keyboard_key(code)).await;
            toast(ev, tr("admin_panels.display_reset", &[])).await?;
            ignore_not_modified(
                ev.edit(panel_display_config_text(&panel, None))
                    .buttons(create_panel_display_config_submenu(code))
                    .await,
            )?;
        }
        "panel_add_group_toggle" => {
            if state::get_step(ctx, user_id).await.as_deref() != Some("AddPanel_select_group") {
                return alert(ev, tr("admin_panels.add_not_active", &[])).await;
            }
            let Ok(group_id) = int_at(&parts, 1) else {
                return alert(ev, tr("admin_panels.invalid_group_id", &[])).await;
            };
            let groups = get_add_panel_groups_from_redis(ctx, user_id).await;
            if groups.is_empty() {
                return alert(ev, tr("admin_panels.groups_unavailable", &[])).await;
            }
            let mut selected =
                step_data_to_group_ids(&state::get_data(ctx, user_id, "panel_selected_groups").await);
            toggle_group(&mut selected, group_id);
            set_data(ev, "panel_selected_groups", json!(selected)).await;
            edit_add_group_selection(ev, &groups, &selected).await?;
        }
        "panel_add_group_select_all" => {
            if state::get_step(ctx, user_id).await.as_deref() != Some("AddPanel_select_group") {
                return alert(ev, tr("admin_panels.add_not_active", &[])).await;
            }
            let groups = get_add_panel_groups_from_redis(ctx, user_id).await;
            if groups.is_empty() {
                return alert(ev, tr("admin_panels.groups_unavailable", &[])).await;
            }
            set_data(ev, "panel_selected_groups", json!([])).await;
            edit_add_group_selection(ev, &groups, &[]).await?;
        }
        "panel_add_group_confirm" => {
            if state::get_step(ctx, user_id).await.as_deref() != Some("AddPanel_select_group") {
                return alert(ev, tr("admin_panels.add_not_active", &[])).await;
            }
            let selected =
                step_data_to_group_ids(&state::get_data(ctx, user_id, "panel_selected_groups").await);
            let selected_ids = (!selected.is_empty()).then_some(selected.as_slice());
            let result = confirm_add_panel(ev, selected_ids).await;
            clear_cached_panel_groups("add", user_id, None);
            result?;
        }
        "panel_add_group_cancel" => {
            clear_cached_panel_groups("add", user_id, None);
            state::clear_user(ctx, user_id).await;
            set_step(ev, "panel").await;
            ev.edit(tr("admin_panels.add_cancelled", &[]))
                .buttons(panel_xui_buttons())
                .await?;
        }
        "panel_add_type" => {
            if state::get_step(ctx, user_id).await.as_deref() != Some("AddPanel_type") {
                return alert(ev, tr("admin_panels.add_not_active", &[])).await;
            }
            let Some(kind) = parts.get(1).and_then(|value| PanelType::parse(value)) else {
                return alert(ev, tr("admin_panels.invalid_panel", &[])).await;
            };
            set_data(ev, "panel_type", kind.as_str()).await;
            ev.edit(url_prompt(kind))
                .buttons(row(tr("common.cancel", &[]), "panel_add_group_cancel"))
                .await?;
            set_step(ev, "AddPanel_url").await;
        }
        "panel_add_auth" => {
            let auth_mode = parts.get(1).copied().unwrap_or_default();
            if state::get_step(ctx, user_id).await.as_deref() != Some("AddPanel_auth_type") {
                return alert(ev, tr("admin_panels.add_not_active", &[])).await;
            }
            let (prompt, step) = match auth_mode {
                "password" => (tr("admin_panels.username_prompt", &[]), "AddPanel_username"),
                "api_key" => (tr("admin_panels.api_key_prompt", &[]), "AddPanel_api_key"),
                _ => return alert(ev, tr("admin_panels.invalid_login_method", &[])).await,
            };
            set_data(ev, "auth_type", auth_mode).await;
            ev.edit(prompt)
                .buttons(row(tr("common.cancel", &[]), "panel_add_group_cancel"))
                .await?;
            set_step(ev, step).await;
        }
        "panel_auth_type" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) =
                panel_or_alert(ev, code, &tr("admin_panels.panel_not_found_plain", &[])).await?
            else {
                return Ok(());
            };
            if !panel.kind().supports_password_login() {
                ev.edit(tr(
                    "panel_types.token_login_settings",
                    &[("name", &panel.name), ("url", &panel.base_url)],
                ))
                .buttons(vec![
                    vec![InlineButton::inline(
                        tr("admin_panels.change_url_button", &[]),
                        format!("change_panel_url:{code}"),
                    )],
                    vec![InlineButton::inline(
                        tr("panel_types.change_token_button", &[]),
                        format!("panel_auth_set:api_key:{code}"),
                    )],
                    vec![InlineButton::inline(
                        tr("common.back", &[]),
                        format!("panel_info:{code}"),
                    )],
                ])
                .await?;
                return Ok(());
            }
            ev.edit(tr(
                "admin_panels.login_settings",
                &[("name", &panel.name), ("url", &panel.base_url)],
            ))
            .buttons(vec![
                vec![InlineButton::inline(
                    tr("admin_panels.change_url_button", &[]),
                    format!("change_panel_url:{code}"),
                )],
                vec![InlineButton::inline(
                    tr("admin_panels.password_login_button", &[]),
                    format!("panel_auth_set:password:{code}"),
                )],
                vec![InlineButton::inline(
                    "🔑 API Key",
                    format!("panel_auth_set:api_key:{code}"),
                )],
                vec![InlineButton::inline(
                    tr("common.back", &[]),
                    format!("panel_info:{code}"),
                )],
            ])
            .await?;
        }
        "change_panel_url" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) =
                panel_or_alert(ev, code, &tr("admin_panels.panel_not_found_plain", &[])).await?
            else {
                return Ok(());
            };
            ev.edit(change_url_prompt(&panel))
                .buttons(row(tr("common.cancel", &[]), format!("panel_auth_type:{code}")))
                .await?;
            set_step(ev, "ChangePanelUrl").await;
            set_data(ev, "ChangePanelUrl", code).await;
        }
        "panel_auth_set" => {
            let [_, auth_mode, code_raw] = exact::<3>(&parts)?;
            let code: i64 = code_raw.parse()?;
            let Some(panel) =
                panel_or_alert(ev, code, &tr("admin_panels.panel_not_found_plain", &[])).await?
            else {
                return Ok(());
            };
            let kind = panel.kind();
            let (prompt, step) = match auth_mode {
                "password" if kind.supports_password_login() => (
                    tr("admin_panels.new_username_prompt", &[]),
                    "ChangePanelAuth_username",
                ),
                "api_key" if kind.required_permissions().is_empty() => (
                    tr("admin_panels.new_api_key_prompt", &[]),
                    "ChangePanelAuth_api_key",
                ),
                "api_key" => (token_prompt(kind), "ChangePanelAuth_api_key"),
                _ => return alert(ev, tr("admin_panels.invalid_login_method", &[])).await,
            };
            ev.edit(prompt)
                .buttons(row(tr("common.cancel", &[]), format!("panel_auth_type:{code}")))
                .await?;
            set_step(ev, step).await;
            set_data(ev, "change_panel_auth_code", code).await;
        }
        "change_panel_group" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_missing", &[])).await? else {
                return Ok(());
            };
            let groups = match fetch_panel_groups(ctx, &panel).await {
                Ok(groups) => groups,
                Err(err @ PanelError::Status(_)) => {
                    return alert(ev, format!("HTTP error occurred: {err}")).await;
                }
                Err(err) => return Err(err.into()),
            };
            let mut selected_ids: Vec<i64> = panel_default_group_ids(&panel)
                .into_iter()
                .filter(|gid| groups.iter().any(|(id, _)| id == gid))
                .collect();
            selected_ids.sort_unstable();
            selected_ids.dedup();
            cache_panel_groups("change", user_id, &groups, Some(panel.code));
            set_data(ev, "panel_change_target", panel.code.to_string()).await;
            set_data(ev, "panel_change_selected", json!(selected_ids)).await;
            edit_change_group_selection(ev, panel.code, &groups, &selected_ids).await?;
        }
        "panel_update_group_toggle" | "panel_update_group_select_all" | "panel_update_group_confirm" => {
            let parsed: Option<(i64, Option<i64>)> = if name == "panel_update_group_toggle" {
                match exact::<3>(&parts) {
                    Ok([_, code, gid]) => match (code.parse::<i64>(), gid.parse::<i64>()) {
                        (Ok(code), Ok(gid)) => Some((code, Some(gid))),
                        _ => None,
                    },
                    Err(_) => None,
                }
            } else {
                int_at(&parts, 1).ok().map(|code| (code, None))
            };
            let Some((code, group_id)) = parsed else {
                return alert(ev, tr("admin_panels.invalid_id", &[])).await;
            };
            let target =
                value_text(&state::get_data(ctx, user_id, "panel_change_target").await).unwrap_or_default();
            if target.is_empty() || target.trim().parse::<i64>().ok() != Some(code) {
                return alert(ev, tr("admin_panels.operation_expired", &[])).await;
            }
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_missing", &[])).await? else {
                return Ok(());
            };
            let mut groups = get_cached_panel_groups("change", user_id, Some(code));
            if groups.is_empty() {
                groups = match fetch_panel_groups(ctx, &panel).await {
                    Ok(groups) => groups,
                    Err(err @ PanelError::Status(_)) => {
                        return alert(ev, format!("HTTP error occurred: {err}")).await;
                    }
                    Err(err) => return Err(err.into()),
                };
                cache_panel_groups("change", user_id, &groups, Some(code));
            }
            match name {
                "panel_update_group_toggle" => {
                    let mut selected =
                        step_data_to_group_ids(&state::get_data(ctx, user_id, "panel_change_selected").await);
                    toggle_group(&mut selected, group_id.unwrap_or_default());
                    set_data(ev, "panel_change_selected", json!(selected)).await;
                    edit_change_group_selection(ev, code, &groups, &selected).await?;
                }
                "panel_update_group_select_all" => {
                    set_data(ev, "panel_change_selected", json!([])).await;
                    edit_change_group_selection(ev, code, &groups, &[]).await?;
                }
                _ => {
                    let selected =
                        step_data_to_group_ids(&state::get_data(ctx, user_id, "panel_change_selected").await);
                    let storage_value = serialize_group_ids(&selected);
                    update_panel(
                        ctx,
                        panel.code,
                        vec![(
                            "default_group_ids",
                            storage_value.map_or(Value::Null, Value::String),
                        )],
                    )
                    .await?;
                    let summary = summarize_selected_groups(&groups, &selected);
                    ev.edit(tr("admin_panels.default_group_changed", &[("groups", &summary)]))
                        .buttons(row(tr("common.back", &[]), format!("panel_info:{}", panel.code)))
                        .await?;
                    set_data(ev, "panel_change_target", "").await;
                    set_data(ev, "panel_change_selected", json!([])).await;
                    clear_cached_panel_groups("change", user_id, Some(code));
                }
            }
        }
        "panel_update_group_cancel" => {
            let Ok(code) = int_at(&parts, 1) else {
                return alert(ev, tr("admin_panels.invalid_id", &[])).await;
            };
            set_data(ev, "panel_change_target", "").await;
            set_data(ev, "panel_change_selected", json!([])).await;
            clear_cached_panel_groups("change", user_id, Some(code));
            ev.edit(tr("admin_panels.default_group_cancelled", &[]))
                .buttons(row(tr("common.back", &[]), format!("panel_info:{code}")))
                .await?;
        }
        "panel_toggle_status" => {
            let code_raw = parts.get(1).copied().unwrap_or_default();
            let mut panel = panels_repo::get_panel_by_code(&ctx.app.db, code_raw)
                .await?
                .context("'NoneType' object has no attribute 'name'")?;
            let info = tr(
                "admin_panels.summary_plain",
                &[
                    ("name", &panel.name),
                    ("code", &panel.code),
                    ("status", &py_bool(panel.enable)),
                    ("url", &panel.base_url),
                    ("tunnel_url", &panel.tunnel_url.as_deref().unwrap_or("None")),
                ],
            );
            let enabled = !panel.enable.unwrap_or(false);
            panel.enable = Some(enabled);
            panels_repo::update_panel(&ctx.app.db, code_raw, vec![("enable", json!(enabled))]).await?;
            update_panel_buttons(ev, &panel, &info, &tr("admin_panels.server_status_pending", &[])).await?;
        }
        "panel_toggle_shop_sale" | "panel_toggle_reseller_sale" => {
            let code = int_at(&parts, 1)?;
            let is_shop = name == "panel_toggle_shop_sale";
            let saved = mutate_panel_feature_settings(ctx, code, |settings| {
                toggle_panel_sales_setting(
                    settings,
                    if is_shop {
                        "shop_enabled"
                    } else {
                        "reseller_enabled"
                    },
                );
            })
            .await?;
            if !saved {
                return alert(ev, tr("admin_panels.settings_save_failed", &[])).await;
            }
            let panel = load_panel(ctx, code).await?.context("panel not found")?;
            let text = if is_shop {
                tr(
                    "admin_panels.service_sale_toggled",
                    &[("status", &status_text(panels_repo::panel_shop_sale_flag(&panel)))],
                )
            } else {
                tr(
                    "admin_panels.reseller_sale_toggled",
                    &[("status", &status_text(panel_reseller_sale_flag(&panel)))],
                )
            };
            toast(ev, text).await?;
            update_panel_buttons(
                ev,
                &panel,
                &build_panel_summary_block(&panel),
                &tr("admin_panels.server_status_pending", &[]),
            )
            .await?;
        }
        "panel_user_limit" => {
            let code = int_at(&parts, 1)?;
            if let Some(panel) = load_panel(ctx, code).await? {
                let current_services = panels_repo::count_panel_users(&ctx.app.db, code).await?;
                let current_limit = panels_repo::panel_user_limit(&panel)
                    .filter(|limit| *limit != 0)
                    .map_or_else(|| tr("admin_panels.unlimited", &[]), |limit| limit.to_string());
                edit_user_limit_menu(ev, &panel, current_services, &current_limit).await?;
            }
        }
        "set_user_limit" => {
            let code = int_at(&parts, 1)?;
            set_data(ev, "panel_user_limit_code", code).await;
            set_step(ev, "waiting_user_limit").await;
            ev.edit(tr("admin_panels.config_limit_prompt", &[]))
                .buttons(row(tr("common.cancel", &[]), format!("panel_info:{code}")))
                .await?;
        }
        "unlimited_users" => {
            let code = int_at(&parts, 1)?;
            update_panel(ctx, code, vec![("user_limit", Value::Null)]).await?;
            let panel = load_panel(ctx, code).await?;
            alert(ev, tr("admin_panels.config_limit_removed", &[])).await?;
            let current_services = panels_repo::count_panel_users(&ctx.app.db, code).await?;
            let panel = panel.context("'NoneType' object has no attribute 'name'")?;
            edit_user_limit_menu(ev, &panel, current_services, &tr("admin_panels.unlimited", &[])).await?;
        }
        "panel_btn_zaman"
        | "panel_btn_hajm"
        | "panel_webhook_notifications"
        | "panel_renew_volume_mode"
        | "panel_renew_time_mode"
        | "panel_display_mode" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = load_panel(ctx, code).await? else {
                return Ok(());
            };
            let (field, value, message) = match name {
                "panel_btn_zaman" => {
                    let new_status = !panel_button_enabled(&panel, "btn_zaman");
                    (
                        "btn_zaman",
                        json!(new_status),
                        tr(
                            "admin_panels.time_sale_changed",
                            &[("status", &status_text(new_status))],
                        ),
                    )
                }
                "panel_btn_hajm" => {
                    let new_status = !panel_button_enabled(&panel, "btn_hajm");
                    (
                        "btn_hajm",
                        json!(new_status),
                        tr(
                            "admin_panels.volume_sale_changed",
                            &[("status", &status_text(new_status))],
                        ),
                    )
                }
                "panel_webhook_notifications" => {
                    let new_status = !panel_webhook_notifications_enabled(&panel);
                    let label = if new_status {
                        tr("admin_panels.alerts_webhook", &[])
                    } else {
                        tr("admin_panels.alerts_bot", &[])
                    };
                    (
                        "webhook_notifications_enabled",
                        json!(new_status),
                        tr("admin_panels.alerts_changed", &[("mode", &label)]),
                    )
                }
                "panel_renew_volume_mode" => {
                    let new_status = !panel_renew_volume_remaining_mode(&panel);
                    let label = if new_status {
                        tr("admin_panels.renew_volume_remaining", &[])
                    } else {
                        tr("admin_panels.renew_volume_add", &[])
                    };
                    (
                        "renew_volume_remaining_mode",
                        json!(new_status),
                        tr("admin_panels.renew_volume_changed", &[("mode", &label)]),
                    )
                }
                "panel_renew_time_mode" => {
                    let new_status = !panel_renew_time_add_mode(&panel);
                    let label = if new_status {
                        tr("admin_panels.renew_time_after_end", &[])
                    } else {
                        tr("admin_panels.renew_time_from_today", &[])
                    };
                    (
                        "renew_time_add_mode",
                        json!(new_status),
                        tr("admin_panels.renew_time_changed", &[("mode", &label)]),
                    )
                }
                _ => {
                    let new_mode = if panel_display_mode(&panel) == "classic" {
                        "duration_first"
                    } else {
                        "classic"
                    };
                    let label = if new_mode == "duration_first" {
                        tr("admin_panels.display_duration_first", &[])
                    } else {
                        tr("admin_panels.display_classic", &[])
                    };
                    (
                        "display_mode",
                        json!(new_mode),
                        tr("admin_panels.display_mode_changed", &[("mode", &label)]),
                    )
                }
            };
            update_panel(ctx, code, vec![(field, value)]).await?;
            let panel = load_panel(ctx, code).await?.context("panel not found")?;
            alert(ev, message).await?;
            if field == "webhook_notifications_enabled" && has_own_webhook(&panel) {
                return show_webhook_setup(ev, &panel).await;
            }
            update_panel_buttons(
                ev,
                &panel,
                &legacy_info_string(&panel, false),
                &tr("admin_panels.server_status_pending", &[]),
            )
            .await?;
        }
        "panel_webhook_setup" => {
            let code = int_at(&parts, 1)?;
            if let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await? {
                show_webhook_setup(ev, &panel).await?;
            }
        }
        "panel_config_import" => {
            let code = int_at(&parts, 1)?;
            let page = if parts.len() > 2 { int_at(&parts, 2)? } else { 0 };
            if let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await? {
                show_config_import(ev, &panel, usize::try_from(page).unwrap_or(0)).await?;
            }
        }
        "panel_config_import_ok" => {
            let code = int_at(&parts, 1)?;
            let last_id = int_at(&parts, 2)?;
            if let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await? {
                approve_config_import(ev, &panel, last_id).await?;
            }
        }
        "panel_config_import_off" => {
            let code = int_at(&parts, 1)?;
            if let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await? {
                stop_config_import(ev, &panel).await?;
            }
        }
        "panel_ms_buttons" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            show_panel_ms_buttons_menu(ev, &panel).await?;
            ev.answer().await?;
        }
        "panel_ms_btn" => {
            if parts.len() != 3 {
                return alert(ev, tr("admin_panels.invalid_request", &[])).await;
            }
            let Some((_, attr, label)) = PANEL_MS_BUTTON_TOGGLES
                .iter()
                .find(|(key, _, _)| *key == parts[1])
            else {
                return alert(ev, tr("admin_panels.invalid_button", &[])).await;
            };
            let code = int_at(&parts, 2)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            let new_status = !panel_button_enabled(&panel, attr);
            update_panel(ctx, code, vec![(*attr, json!(new_status))]).await?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            alert(
                ev,
                tr(
                    "admin_panels.button_changed",
                    &[("button", &tr(label, &[])), ("status", &status_text(new_status))],
                ),
            )
            .await?;
            show_panel_ms_buttons_menu(ev, &panel).await?;
        }
        "panel_ms_reseller_header" => {
            alert(ev, tr("admin_panels.reseller_buttons_note", &[])).await?;
        }
        "panel_ms_reseller_btn" => {
            if parts.len() != 3 {
                return alert(ev, tr("admin_panels.invalid_request", &[])).await;
            }
            let btn_key = parts[1];
            let Some((_, label)) = PANEL_MS_RESELLER_BUTTON_TOGGLES
                .iter()
                .find(|(key, _)| *key == btn_key)
            else {
                return alert(ev, tr("admin_panels.invalid_reseller_button", &[])).await;
            };
            let code = int_at(&parts, 2)?;
            let saved = mutate_panel_feature_settings(ctx, code, |settings| {
                toggle_panel_reseller_button_setting(settings, btn_key);
            })
            .await?;
            if !saved {
                return alert(ev, tr("admin_panels.settings_save_failed", &[])).await;
            }
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            let new_status = panel_reseller_button_settings(&panel)
                .get(btn_key)
                .is_some_and(pgb_services::payments::support::truthy);
            alert(
                ev,
                tr(
                    "admin_panels.button_changed",
                    &[("button", &tr(label, &[])), ("status", &status_text(new_status))],
                ),
            )
            .await?;
            show_panel_ms_buttons_menu(ev, &panel).await?;
        }
        "panel_volume_plans" | "panel_time_plans" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            if name == "panel_volume_plans" {
                show_panel_volume_plans_menu(ev, &panel).await?;
            } else {
                show_panel_time_plans_menu(ev, &panel).await?;
            }
        }
        "panel_add_volume_plan" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            set_step(ev, &format!("add_volume_plan_storage:{code}")).await;
            ev.edit(tr("admin_panels.add_volume_plan", &[("name", &panel.name)]))
                .buttons(row(tr("common.back", &[]), format!("panel_volume_plans:{code}")))
                .await?;
        }
        "panel_add_time_plan" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            set_step(ev, &format!("add_time_plan_duration:{code}")).await;
            ev.edit(tr("admin_panels.add_time_plan", &[("name", &panel.name)]))
                .buttons(row(tr("common.back", &[]), format!("panel_time_plans:{code}")))
                .await?;
        }
        "panel_volume_plan" => {
            let code = int_at(&parts, 1)?;
            let plan_id = int_at(&parts, 2)?;
            let panel = load_panel(ctx, code).await?;
            let plan = panel
                .as_ref()
                .and_then(|panel| get_panel_volume_plan(panel, plan_id));
            let (Some(panel), Some(plan)) = (panel, plan) else {
                return alert(ev, tr("admin_panels.plan_not_found", &[])).await;
            };
            ev.edit(panel_volume_plan_info_text(&panel, &plan))
                .buttons(build_panel_volume_plan_info_buttons(code, plan_id))
                .await?;
        }
        "panel_time_plan" => {
            let code = int_at(&parts, 1)?;
            let plan_id = int_at(&parts, 2)?;
            let panel = load_panel(ctx, code).await?;
            let plan = panel
                .as_ref()
                .and_then(|panel| get_panel_time_plan(panel, plan_id));
            let (Some(panel), Some(plan)) = (panel, plan) else {
                return alert(ev, tr("admin_panels.plan_not_found", &[])).await;
            };
            ev.edit(panel_time_plan_info_text(&panel, &plan))
                .buttons(build_panel_time_plan_info_buttons(code, plan_id))
                .await?;
        }
        "panel_edit_volume_storage"
        | "panel_edit_volume_price"
        | "panel_edit_time_duration"
        | "panel_edit_time_price" => {
            let code = int_at(&parts, 1)?;
            let plan_id = int_at(&parts, 2)?;
            let (step, prompt, back) = match name {
                "panel_edit_volume_storage" => (
                    "edit_volume_plan_storage",
                    tr("admin_panels.new_volume_prompt", &[]),
                    "panel_volume_plan",
                ),
                "panel_edit_volume_price" => (
                    "edit_volume_plan_price",
                    tr("admin_panels.new_price_prompt", &[]),
                    "panel_volume_plan",
                ),
                "panel_edit_time_duration" => (
                    "edit_time_plan_duration",
                    tr("admin_panels.new_duration_prompt", &[]),
                    "panel_time_plan",
                ),
                _ => (
                    "edit_time_plan_price",
                    tr("admin_panels.new_price_prompt", &[]),
                    "panel_time_plan",
                ),
            };
            set_step(ev, &format!("{step}:{code}:{plan_id}")).await;
            ev.edit(prompt)
                .buttons(row(tr("common.back", &[]), format!("{back}:{code}:{plan_id}")))
                .await?;
        }
        "panel_delete_volume_plan" | "panel_delete_time_plan" => {
            let code = int_at(&parts, 1)?;
            let plan_id = int_at(&parts, 2)?;
            let is_volume = name == "panel_delete_volume_plan";
            let saved = mutate_panel_feature_settings(ctx, code, |settings| {
                if is_volume {
                    delete_volume_plan_from_feature_settings(settings, plan_id);
                } else {
                    delete_time_plan_from_feature_settings(settings, plan_id);
                }
            })
            .await?;
            if !saved {
                return alert(ev, tr("admin_panels.delete_failed", &[])).await;
            }
            toast(
                ev,
                if is_volume {
                    tr("admin_panels.volume_plan_deleted", &[])
                } else {
                    tr("admin_panels.time_plan_deleted", &[])
                },
            )
            .await?;
            if let Some(panel) = load_panel(ctx, code).await? {
                if is_volume {
                    show_panel_volume_plans_menu(ev, &panel).await?;
                } else {
                    show_panel_time_plans_menu(ev, &panel).await?;
                }
            }
        }
        "edit_volume_plan_display" | "edit_time_plan_display" => {
            let code = int_at(&parts, 1)?;
            let plan_id = int_at(&parts, 2)?;
            let is_volume = name == "edit_volume_plan_display";
            let Some((panel, body)) = plan_display_text(ctx, code, plan_id, is_volume).await? else {
                return alert(ev, tr("admin_panels.plan_not_found", &[])).await;
            };
            let _ = panel;
            set_data(ev, &format!("{name}_msg_id"), ev.message_id().to_string()).await;
            ev.edit(body)
                .buttons(plan_display_submenu(code, plan_id, is_volume))
                .await?;
        }
        "volume_plan_btn_edit_text" | "time_plan_btn_edit_text" => {
            let code = int_at(&parts, 1)?;
            let plan_id = int_at(&parts, 2)?;
            let is_volume = name == "volume_plan_btn_edit_text";
            let Some(panel) = load_panel(ctx, code).await? else {
                return alert(ev, tr("admin_panels.plan_not_found", &[])).await;
            };
            let (custom, default_tpl, preview, placeholders) = if is_volume {
                let Some(plan) = get_panel_volume_plan(&panel, plan_id) else {
                    return alert(ev, tr("admin_panels.plan_not_found", &[])).await;
                };
                (
                    plan.display_button_text.clone(),
                    tr("panel_buttons.volume_plan_button", &[]),
                    default_volume_upgrade_button_text(&plan),
                    "<code>{gig}</code> <code>{price}</code>",
                )
            } else {
                let Some(plan) = get_panel_time_plan(&panel, plan_id) else {
                    return alert(ev, tr("admin_panels.plan_not_found", &[])).await;
                };
                (
                    plan.display_button_text.clone(),
                    tr("panel_buttons.time_plan_button", &[]),
                    default_time_upgrade_button_text(&plan),
                    "<code>{days}</code> <code>{price}</code>",
                )
            };
            let custom = custom.unwrap_or_default().trim().to_string();
            let tpl = if custom.is_empty() {
                default_tpl.to_string()
            } else {
                custom
            };
            let kind = if is_volume { "volume" } else { "time" };
            set_step(ev, &format!("edit_{kind}_plan_display:{code}:{plan_id}")).await;
            set_data(
                ev,
                &format!("edit_{kind}_plan_display_msg_id"),
                ev.message_id().to_string(),
            )
            .await;
            ev.edit(tr(
                "admin_panels.plan_text_prompt",
                &[
                    ("placeholders", &placeholders),
                    ("template", &tpl),
                    ("preview", &preview),
                ],
            ))
            .buttons(row(
                tr("common.back", &[]),
                format!("edit_{kind}_plan_display:{code}:{plan_id}"),
            ))
            .html()
            .await?;
        }
        "volume_plan_btn_color" | "time_plan_btn_color" => {
            if parts.len() < 4 {
                return alert(ev, tr("admin_panels.invalid_request", &[])).await;
            }
            let code = int_at(&parts, 1)?;
            let plan_id = int_at(&parts, 2)?;
            let style_val = parts[3];
            let is_volume = name == "volume_plan_btn_color";
            let style = if style_val == "none" { "" } else { style_val };
            let update = PlanUpdate {
                button_style: Some(style.to_string()),
                set_button_style: true,
                ..PlanUpdate::default()
            };
            if !mutate_plan(ctx, code, plan_id, is_volume, update).await? {
                return alert(ev, tr("admin_panels.save_failed", &[])).await;
            }
            let Some((_, body)) = plan_display_text(ctx, code, plan_id, is_volume).await? else {
                return alert(ev, tr("admin_panels.plan_not_found", &[])).await;
            };
            let notice = if style_val == "none" {
                tr("admin_panels.button_color_cleared", &[])
            } else {
                tr(
                    "admin_panels.button_color_changed",
                    &[("color", &style_label(Some(style_val)).unwrap_or(style_val))],
                )
            };
            toast(ev, notice).await?;
            ev.edit(body)
                .buttons(plan_display_submenu(code, plan_id, is_volume))
                .await?;
        }
        "volume_plan_btn_icon" | "time_plan_btn_icon" => {
            let code = int_at(&parts, 1)?;
            let plan_id = int_at(&parts, 2)?;
            let kind = if name == "volume_plan_btn_icon" {
                "volume"
            } else {
                "time"
            };
            set_data(ev, &format!("{kind}_plan_icon_panel_code"), code.to_string()).await;
            set_data(ev, &format!("{kind}_plan_icon_plan_id"), plan_id.to_string()).await;
            set_step(ev, &format!("{kind}_plan_set_icon")).await;
            ev.edit(tr("admin_panels.premium_document_prompt", &[]))
                .buttons(row(
                    tr("common.back", &[]),
                    format!("edit_{kind}_plan_display:{code}:{plan_id}"),
                ))
                .await?;
        }
        "volume_plan_btn_icon_clear"
        | "time_plan_btn_icon_clear"
        | "volume_plan_btn_display_reset"
        | "time_plan_btn_display_reset" => {
            let code = int_at(&parts, 1)?;
            let plan_id = int_at(&parts, 2)?;
            let is_volume = name.starts_with("volume_");
            let is_reset = name.ends_with("_display_reset");
            let update = if is_reset {
                PlanUpdate {
                    reset_display: true,
                    ..PlanUpdate::default()
                }
            } else {
                PlanUpdate {
                    clear_button_icon: true,
                    ..PlanUpdate::default()
                }
            };
            if !mutate_plan(ctx, code, plan_id, is_volume, update).await? {
                return alert(
                    ev,
                    if is_reset {
                        tr("admin_panels.reset_failed", &[])
                    } else {
                        tr("admin_panels.save_failed", &[])
                    },
                )
                .await;
            }
            let Some((_, body)) = plan_display_text(ctx, code, plan_id, is_volume).await? else {
                return alert(ev, tr("admin_panels.plan_not_found", &[])).await;
            };
            toast(
                ev,
                if is_reset {
                    tr("admin_panels.plan_display_reset", &[])
                } else {
                    tr("admin_panels.button_icon_cleared", &[])
                },
            )
            .await?;
            ev.edit(body)
                .buttons(plan_display_submenu(code, plan_id, is_volume))
                .await?;
        }
        "panel_custom_buy" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            show_panel_custom_buy_menu(ev, &panel).await?;
        }
        "panel_custom_buy_toggle" => {
            let code = int_at(&parts, 1)?;
            if panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[]))
                .await?
                .is_none()
            {
                return Ok(());
            }
            if !mutate_panel_feature_settings(ctx, code, toggle_custom_buy_enabled).await? {
                return alert(ev, tr("admin_panels.settings_save_failed", &[])).await;
            }
            let panel = load_panel(ctx, code).await?.context("panel not found")?;
            let settings = panel_custom_buy_settings(&panel);
            let ready = settings.is_ready();
            if settings.enabled && !ready {
                alert(ev, tr("admin_panels.custom_buy_needs_rates", &[])).await?;
            } else {
                let state = if ready {
                    tr("common.active", &[])
                } else {
                    tr("common.inactive", &[])
                };
                alert(ev, tr("admin_panels.custom_buy_changed", &[("state", &state)])).await?;
            }
            show_panel_custom_buy_menu(ev, &panel).await?;
        }
        "panel_custom_buy_price_gb" | "panel_custom_buy_price_day" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            let settings = panel_custom_buy_settings(&panel);
            set_data(ev, "panel_custom_buy_code", code.to_string()).await;
            let text = if name == "panel_custom_buy_price_gb" {
                set_step(ev, "waiting_custom_buy_price_gb").await;
                tr(
                    "admin_panels.price_per_gb_prompt",
                    &[
                        ("name", &panel.name),
                        ("price", &fmt_int_commas(settings.price_per_gb)),
                    ],
                )
            } else {
                set_step(ev, "waiting_custom_buy_price_day").await;
                tr(
                    "admin_panels.price_per_day_prompt",
                    &[
                        ("name", &panel.name),
                        ("price", &fmt_int_commas(settings.price_per_day)),
                    ],
                )
            };
            ev.edit(text)
                .buttons(row(tr("common.cancel", &[]), format!("panel_custom_buy:{code}")))
                .await?;
        }
        "panel_reseller_capacity_toggle" | "panel_reseller_capacity_price" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            alert(ev, tr("admin_panels.extra_users_moved_note", &[])).await?;
            show_panel_reseller_capacity_menu(ev, &panel).await?;
        }
        "panel_reseller_capacity" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            show_panel_reseller_capacity_menu(ev, &panel).await?;
        }
        "panel_expired_delete" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            let (text, buttons) = build_panel_expired_delete_content(&panel);
            ignore_not_modified(ev.edit(text).html().buttons(buttons).await)?;
        }
        "panel_expired_delete_toggle" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            let new_status = !panel_expired_auto_delete_enabled(&panel);
            update_panel(
                ctx,
                code,
                vec![("expired_auto_delete_enabled", json!(new_status))],
            )
            .await?;
            alert(
                ev,
                if new_status {
                    tr("admin_panels.auto_delete_on", &[])
                } else {
                    tr("admin_panels.auto_delete_off", &[])
                },
            )
            .await?;
            let panel = load_panel(ctx, code).await?.context("panel not found")?;
            let (text, buttons) = build_panel_expired_delete_content(&panel);
            ignore_not_modified(ev.edit(text).html().buttons(buttons).await)?;
        }
        "panel_expired_grace" => {
            let code = int_at(&parts, 1)?;
            if panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[]))
                .await?
                .is_none()
            {
                return Ok(());
            }
            set_data(ev, "expired_grace_days", code.to_string()).await;
            set_step(ev, "expired_grace_days").await;
            ev.edit(tr(
                "admin_panels.grace_days_prompt",
                &[("min", &MIN_EXPIRED_GRACE_DAYS), ("max", &MAX_EXPIRED_GRACE_DAYS)],
            ))
            .buttons(row(
                tr("common.cancel", &[]),
                format!("panel_expired_delete:{code}"),
            ))
            .await?;
        }
        "panel_settings_help" => {
            let code = int_at(&parts, 1)?;
            let page = if parts.len() > 2 { int_at(&parts, 2)? } else { 0 };
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            ev.edit(build_panel_settings_help_text(&panel, page))
                .buttons(build_panel_settings_help_buttons(&code.to_string(), page))
                .link_preview(false)
                .await?;
            ev.answer().await?;
        }
        "panel_subscription_link_mode" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = load_panel(ctx, code).await? else {
                return Ok(());
            };
            let next_mode = match resolve_subscription_link_mode(&panel).as_str() {
                "both" => "main",
                "main" => "tunnel",
                _ => "both",
            };
            update_panel(ctx, code, vec![("subscription_link_mode", json!(next_mode))]).await?;
            let mode_text = match next_mode {
                "both" => tr("admin_panels.link_mode_both", &[]),
                "main" => tr("admin_panels.link_mode_main", &[]),
                _ => tr("admin_panels.link_mode_tunnel", &[]),
            };
            alert(ev, tr("admin_panels.link_mode_changed", &[("mode", &mode_text)])).await?;
            update_panel_buttons(
                ev,
                &panel,
                &legacy_info_string(&panel, true),
                &tr("admin_panels.server_status_pending", &[]),
            )
            .await?;
        }
        "panel_single_config_links" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            let current_selection = panel_single_config_link_indexes(&panel);
            let current_status = summarize_single_config_link_selection(&current_selection);
            let mut buttons = row(
                tr("admin_panels.set_link_indexes_button", &[]),
                format!("panel_single_config_links_set:{code}"),
            );
            if !current_selection.trim().is_empty() {
                buttons.push(vec![InlineButton::inline(
                    tr("admin_panels.disable_single_links_button", &[]),
                    format!("panel_single_config_links_clear:{code}"),
                )]);
            }
            buttons.push(vec![InlineButton::inline(
                tr("common.back", &[]),
                format!("panel_info:{code}"),
            )]);
            ev.edit(tr(
                "admin_panels.single_links",
                &[("name", &panel.name), ("current", &current_status)],
            ))
            .buttons(buttons)
            .await?;
        }
        "panel_single_config_links_set" => {
            let code = int_at(&parts, 1)?;
            if panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[]))
                .await?
                .is_none()
            {
                return Ok(());
            }
            set_data(ev, "single_config_links_panel_code", code.to_string()).await;
            set_step(ev, "waiting_single_config_links").await;
            ev.edit(tr("admin_panels.single_links_prompt", &[]))
                .buttons(row(
                    tr("common.cancel", &[]),
                    format!("panel_single_config_links:{code}"),
                ))
                .await?;
        }
        "panel_single_config_links_clear" => {
            let code = int_at(&parts, 1)?;
            let Some(mut panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            update_panel(ctx, code, vec![("single_config_link_indexes", json!(""))]).await?;
            alert(ev, tr("admin_panels.single_links_disabled", &[])).await?;
            let mut settings = pgb_services::webapp::panel_settings::subscription_settings(&panel);
            settings.insert("single_config_link_indexes".into(), json!(""));
            panel.subscription_settings = Value::Object(settings);
            update_panel_buttons(
                ev,
                &panel,
                &legacy_info_string(&panel, true),
                &tr("admin_panels.server_status_pending", &[]),
            )
            .await?;
        }
        "panel_node_prefixes" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            let (text, buttons) = build_node_prefixes_view(&panel);
            ev.edit(text).buttons(buttons).await?;
        }
        "panel_node_prefix_toggle" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            let token = parts.get(2..).map(|rest| rest.join(":")).unwrap_or_default();
            let Some(prefix) = resolve_prefix_token(&panel, &token) else {
                return alert(ev, tr("admin_panels.invalid_prefix", &[])).await;
            };
            let mut current = panel_node_prefixes(&panel);
            if let Some(index) = current.iter().position(|item| *item == prefix) {
                current.remove(index);
            } else {
                current.push(prefix);
            }
            update_panel(ctx, code, vec![("node_prefixes", json!(current.join(",")))]).await?;
            let panel = load_panel(ctx, code).await?.context("panel not found")?;
            let (text, buttons) = build_node_prefixes_view(&panel);
            ev.edit(text).buttons(buttons).await?;
            toast(ev, tr("admin_panels.prefix_updated", &[])).await?;
        }
        "panel_node_prefix_add_custom" => {
            let code = int_at(&parts, 1)?;
            if panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[]))
                .await?
                .is_none()
            {
                return Ok(());
            }
            set_data(ev, "panel_node_prefix_panel_code", code).await;
            set_step(ev, "waiting_custom_node_prefix").await;
            ev.edit(tr(
                "admin_panels.add_prefix_prompt",
                &[("max_length", &NODE_PREFIX_MAX_LENGTH)],
            ))
            .buttons(row(
                tr("common.cancel", &[]),
                format!("panel_node_prefixes:{code}"),
            ))
            .await?;
        }
        "panel_toggle_show_prefixes" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            let new_status = !panel_show_prefixes_in_locations(&panel);
            update_panel(ctx, code, vec![("show_prefixes_in_locations", json!(new_status))]).await?;
            alert(
                ev,
                tr(
                    "admin_panels.show_prefixes_changed",
                    &[("status", &status_text(new_status))],
                ),
            )
            .await?;
            let panel = load_panel(ctx, code).await?.context("panel not found")?;
            let (text, buttons) = build_node_prefixes_view(&panel);
            ev.edit(text).buttons(buttons).await?;
        }
        "panel_locations" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            set_step(ev, "Menu_panels").await;
            let (text, buttons) = build_locations_view(ctx, &panel).await;
            ev.edit(text).buttons(buttons).html().await?;
        }
        "panel_locations_preview" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            let manual = get_manual_locations_text(ctx, &panel).await.trim().to_string();
            if manual.is_empty() {
                return alert(ev, tr("admin_panels.no_locations_text", &[])).await;
            }
            ev.answer().await?;
            if let Err(err) = ev.respond(manual).await {
                ev.respond(tr("admin_panels.preview_failed", &[("error", &err)]))
                    .plain()
                    .await?;
            }
        }
        "panel_locations_mode" => {
            let code = int_at(&parts, 1)?;
            let mode = parts.get(2).copied().unwrap_or_default();
            if !LOCATIONS_MODES.contains(&mode) {
                return alert(ev, tr("admin_panels.invalid_mode", &[])).await;
            }
            if panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[]))
                .await?
                .is_none()
            {
                return Ok(());
            }
            update_panel(ctx, code, vec![("locations_mode", json!(mode))]).await?;
            let panel = load_panel(ctx, code).await?.context("panel not found")?;
            let (text, buttons) = build_locations_view(ctx, &panel).await;
            ev.edit(text).buttons(buttons).html().await?;
            let no_text = mode == LOCATIONS_MODE_MANUAL
                && get_manual_locations_text(ctx, &panel).await.trim().is_empty();
            let notice = if no_text {
                tr("admin_panels.locations_mode_saved_without_text", &[])
            } else {
                tr("admin_panels.locations_mode_saved", &[])
            };
            ev.answer_text(notice).alert(no_text).await?;
        }
        "panel_locations_edit" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            set_data(ev, LOCATIONS_PANEL_KEY, code).await;
            set_step(ev, STEP_WAITING_LOCATIONS).await;
            let (text, buttons) = locations_edit_prompt(&panel);
            ev.edit(text).buttons(buttons).await?;
        }
        "panel_locations_clear" => {
            let code = int_at(&parts, 1)?;
            if panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[]))
                .await?
                .is_none()
            {
                return Ok(());
            }
            save_manual_locations_text(ctx, code, "").await;
            update_panel(ctx, code, vec![("locations", json!([]))]).await?;
            let panel = load_panel(ctx, code).await?.context("panel not found")?;
            let (text, buttons) = build_locations_view(ctx, &panel).await;
            ev.edit(text).buttons(buttons).html().await?;
            toast(ev, tr("admin_panels.locations_text_cleared", &[])).await?;
        }
        "panel_delete_confirm" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            if panels_repo::delete_panel(&ctx.app.db, code).await? {
                let setting = settings_repo::get_settings(&ctx.app.db).await;
                if let Some(setting) = setting.as_deref()
                    && setting.get_i64("test_panel_id") == Some(code)
                {
                    settings_repo::update_setting(&ctx.app.db, setting.id, &[("test_panel_id", json!(0))])
                        .await;
                }
                alert(ev, tr("admin_panels.panel_deleted", &[("name", &panel.name)])).await?;
                set_step(ev, "Menu_panels").await;
                display_panels(ctx, user_id, 1, Some(ev.message_id())).await?;
            } else {
                alert(ev, tr("admin_panels.panel_delete_failed", &[])).await?;
            }
        }
        "panel_delete" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            ev.edit(tr(
                "admin_panels.delete_confirm",
                &[("name", &panel.name), ("code", &panel.code)],
            ))
            .html()
            .buttons(vec![
                vec![InlineButton::inline(
                    tr("admin_panels.delete_confirm_button", &[]),
                    format!("panel_delete_confirm:{code}"),
                )],
                vec![InlineButton::inline(
                    tr("common.cancel", &[]),
                    format!("panel_info:{code}"),
                )],
            ])
            .await?;
        }
        "panel_set_test_server" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            let setting = settings_repo::get_settings(&ctx.app.db).await;
            update_panel(ctx, code, vec![("test_enabled", json!(true))]).await?;
            if let Some(setting) = setting.as_deref() {
                settings_repo::update_setting(&ctx.app.db, setting.id, &[("test_panel_id", json!(code))])
                    .await;
            }
            alert(ev, tr("admin_panels.trial_enabled", &[("name", &panel.name)])).await?;
            let panel = load_panel(ctx, code).await?.context("panel not found")?;
            let (text, buttons) = build_panel_test_settings_content(ctx, &panel).await?;
            ev.edit(text).html().buttons(buttons).await?;
        }
        "panel_disable_test_server" => {
            let code = int_at(&parts, 1)?;
            let setting = settings_repo::get_settings(&ctx.app.db).await;
            let legacy_code = setting
                .as_deref()
                .and_then(|setting| setting.get_i64("test_panel_id"))
                .unwrap_or(0);
            let panel = load_panel(ctx, code).await?;
            if !panel_test_enabled(panel.as_ref()) && legacy_code != code {
                return alert(ev, tr("admin_panels.not_a_trial_panel", &[])).await;
            }
            update_panel(ctx, code, vec![("test_enabled", json!(false))]).await?;
            if legacy_code == code
                && let Some(setting) = setting.as_deref()
            {
                settings_repo::update_setting(&ctx.app.db, setting.id, &[("test_panel_id", json!(0))]).await;
            }
            alert(ev, tr("admin_panels.trial_disabled", &[])).await?;
            if let Some(panel) = load_panel(ctx, code).await? {
                let (text, buttons) = build_panel_test_settings_content(ctx, &panel).await?;
                ev.edit(text).html().buttons(buttons).await?;
            }
        }
        "panel_test_settings" => {
            let code = int_at(&parts, 1)?;
            let Some(panel) = panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[])).await?
            else {
                return Ok(());
            };
            let (text, buttons) = build_panel_test_settings_content(ctx, &panel).await?;
            ev.edit(text).html().buttons(buttons).await?;
        }
        "panel_test_volume" | "panel_test_duration" => {
            let code = int_at(&parts, 1)?;
            if panel_or_alert(ev, code, &tr("admin_panels.panel_not_found", &[]))
                .await?
                .is_none()
            {
                return Ok(());
            }
            let (key, prompt) = if name == "panel_test_volume" {
                ("test_volume", tr("admin_panels.trial_volume_prompt", &[]))
            } else {
                ("test_duration", tr("admin_panels.trial_duration_prompt", &[]))
            };
            set_data(ev, key, code.to_string()).await;
            set_step(ev, key).await;
            ev.edit(prompt)
                .buttons(row(
                    tr("common.cancel", &[]),
                    format!("panel_test_settings:{code}"),
                ))
                .await?;
        }
        "clear_panel_tunnel_url" => {
            let code = int_at(&parts, 1)?;
            update_panel(ctx, code, vec![("tunnel_url", Value::Null)]).await?;
            let panel = load_panel(ctx, code)
                .await?
                .context("'NoneType' object has no attribute 'name'")?;
            alert(ev, tr("admin_panels.tunnel_url_deleted", &[])).await?;
            let info = build_panel_summary_block(&panel);
            let status = resolve_panel_server_status(ctx, &panel).await;
            update_panel_buttons(ev, &panel, &info, &status).await?;
        }
        _ => {
            misc_callbacks(ev, name, &parts, &data).await?;
        }
    }
    Ok(())
}

fn toggle_group(selected: &mut Vec<i64>, group_id: i64) {
    match selected.iter().position(|gid| *gid == group_id) {
        Some(index) => {
            selected.remove(index);
        }
        None => selected.push(group_id),
    }
}

async fn edit_add_group_selection(
    event: &CallbackEvent,
    groups: &GroupList,
    selected: &[i64],
) -> HandlerResult {
    let kind = get_add_panel_type(event.ctx(), event.sender_id()).await;
    let message = build_add_panel_group_message(kind, groups, selected);
    let buttons = build_group_selection_buttons(
        groups,
        selected,
        |gid| format!("panel_add_group_toggle:{gid}"),
        "panel_add_group_confirm",
        "panel_add_group_cancel",
        Some("panel_add_group_select_all"),
    );
    event.edit(message).buttons(buttons).await?;
    Ok(())
}

async fn edit_change_group_selection(
    event: &CallbackEvent,
    code: i64,
    groups: &GroupList,
    selected: &[i64],
) -> HandlerResult {
    let kind = load_panel(event.ctx(), code)
        .await?
        .map_or_else(PanelType::default, |panel| panel.kind());
    let message = build_change_panel_group_message(kind, groups, selected);
    let buttons = build_group_selection_buttons(
        groups,
        selected,
        |gid| format!("panel_update_group_toggle:{code}:{gid}"),
        &format!("panel_update_group_confirm:{code}"),
        &format!("panel_update_group_cancel:{code}"),
        Some(&format!("panel_update_group_select_all:{code}")),
    );
    event.edit(message).buttons(buttons).await?;
    Ok(())
}

async fn confirm_add_panel(event: &CallbackEvent, selected_ids: Option<&[i64]>) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let failure = match create_panel_with_group(ctx, user_id, selected_ids).await {
        Ok((panel, group_name)) => {
            let edited = event
                .edit(tr(
                    "admin_panels.panel_added",
                    &[
                        ("name", &panel.name),
                        ("group", &group_name.as_deref().unwrap_or("None")),
                    ],
                ))
                .buttons(panel_xui_buttons())
                .await;
            match edited {
                Ok(()) => return Ok(()),
                Err(err) => anyhow::Error::from(err),
            }
        }
        Err(CreatePanelError::Http(err)) => {
            state::clear_user(ctx, user_id).await;
            state::set_step(ctx, user_id, "panel").await;
            event
                .edit(format!("HTTP error occurred: {err}"))
                .buttons(panel_xui_buttons())
                .await?;
            tracing::info!("HTTP error occurred: {err}");
            return Ok(());
        }
        Err(CreatePanelError::MissingPermissions(missing)) => {
            let kind = get_add_panel_type(ctx, user_id).await;
            state::clear_user(ctx, user_id).await;
            state::set_step(ctx, user_id, "panel").await;
            event
                .edit(missing_permissions_text(kind, &missing))
                .buttons(panel_xui_buttons())
                .await?;
            return Ok(());
        }
        Err(CreatePanelError::Invalid(message)) => return alert(event, message).await,
        Err(CreatePanelError::Other(err)) => err,
    };
    state::clear_user(ctx, user_id).await;
    state::set_step(ctx, user_id, "panel").await;
    event
        .edit(format!("An unexpected error occurred: {failure}"))
        .buttons(panel_xui_buttons())
        .await?;
    tracing::info!("An unexpected error occurred: {failure}");
    Ok(())
}

async fn edit_user_limit_menu(
    event: &CallbackEvent,
    panel: &Panels,
    current_services: i64,
    current_limit: &str,
) -> HandlerResult {
    let code = panel.code;
    event
        .edit(tr(
            "admin_panels.config_limit_menu",
            &[
                ("name", &panel.name),
                ("count", &current_services),
                ("limit", &current_limit),
            ],
        ))
        .buttons(vec![
            vec![InlineButton::inline(
                tr("admin_panels.set_config_limit_button", &[]),
                format!("set_user_limit:{code}"),
            )],
            vec![InlineButton::inline(
                tr("admin_panels.remove_config_limit_button", &[]),
                format!("unlimited_users:{code}"),
            )],
            vec![InlineButton::inline(
                tr("common.back", &[]),
                format!("panel_info:{code}"),
            )],
        ])
        .await?;
    Ok(())
}

async fn mutate_plan(
    ctx: &Ctx,
    code: i64,
    plan_id: i64,
    is_volume: bool,
    update: PlanUpdate,
) -> anyhow::Result<bool> {
    mutate_panel_feature_settings(ctx, code, |settings: &mut Map<String, Value>| {
        if is_volume {
            update_volume_plan_in_feature_settings(settings, plan_id, update);
        } else {
            update_time_plan_in_feature_settings(settings, plan_id, update);
        }
    })
    .await
}

async fn plan_display_text(
    ctx: &Ctx,
    code: i64,
    plan_id: i64,
    is_volume: bool,
) -> anyhow::Result<Option<(Panels, String)>> {
    let Some(panel) = load_panel(ctx, code).await? else {
        return Ok(None);
    };
    let text = if is_volume {
        get_panel_volume_plan(&panel, plan_id).map(|plan| volume_plan_display_config_text(&panel, &plan))
    } else {
        get_panel_time_plan(&panel, plan_id).map(|plan| time_plan_display_config_text(&panel, &plan))
    };
    Ok(text.map(|text| (panel, text)))
}

fn plan_display_submenu(code: i64, plan_id: i64, is_volume: bool) -> InlineRows {
    if is_volume {
        create_volume_plan_display_config_submenu(code, plan_id)
    } else {
        create_time_plan_display_config_submenu(code, plan_id)
    }
}

async fn misc_callbacks(event: &CallbackEvent, name: &str, parts: &[&str], data: &str) -> HandlerResult {
    let ev = event;
    let ctx = event.ctx();
    let user_id = event.sender_id();
    match name {
        "backPanel_list" if data == "backPanel_list" => {
            if ctx.app.config.admin_ids.contains(&user_id) {
                set_step(ev, "Menu_panels").await;
                display_panels(ctx, user_id, 1, Some(ev.message_id())).await?;
            }
        }
        "set_panel_login_path" => {
            let code = int_at(parts, 1)?;
            ev.edit(tr("admin_panels.login_path_prompt", &[]))
                .buttons(row(tr("common.cancel", &[]), format!("panel_info:{code}")))
                .await?;
            set_step(ev, "SetPanelLoginPath").await;
            set_data(ev, "SetPanelLoginPath", code).await;
        }
        "set_panel_tunnel_url" => {
            let code = int_at(parts, 1)?;
            ev.edit(tr("admin_panels.tunnel_url_prompt", &[]))
                .buttons(row(tr("common.cancel", &[]), format!("panel_info:{code}")))
                .await?;
            set_step(ev, "SetPanelTunnelUrl").await;
            set_data(ev, "SetPanelTunnelUrl", code).await;
        }
        "change_panel_name" => {
            let code = int_at(parts, 1)?;
            ev.edit(tr("admin_panels.new_name_prompt", &[]))
                .buttons(row(tr("common.back_plain", &[]), format!("panel_info:{code}")))
                .await?;
            set_step(ev, "ChangePanelName").await;
            set_data(ev, "ChangePanelName", code).await;
        }
        "prev" | "next" => {
            let mut current_page = int_at(parts, 1)?;
            let total_panels = panels_repo::get_all_panels(&ctx.app.db).await?.len() as i64;
            let num_pages = (total_panels + 9) / 10;
            if name == "prev" {
                if current_page > 1 {
                    current_page -= 1;
                }
            } else if current_page < num_pages {
                current_page += 1;
            }
            current_page = current_page.min(num_pages).max(1);
            display_panels(ctx, user_id, current_page, Some(ev.message_id())).await?;
        }
        _ => {}
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_callback(
        CallbackFilter::new().func_sync(move |event| admin_callback_filter(&admins, event)),
        panel_admin_callback_handler,
    )?;
    Ok(())
}
