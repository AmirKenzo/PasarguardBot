use pgb_core::i18n::tr;
use pgb_domain::format::conversions::convert_storage;
use pgb_domain::format::traffic::PyNum;
use pgb_domain::models::Panels;
use pgb_domain::pyfmt::{float_repr, fmt_int_commas, py_round_ndigits};
use pgb_domain::repo::{panels as panels_repo, settings as settings_repo};
use pgb_panel::auth::TokenError;
use pgb_panel::models::SystemStats;
use pgb_panel::{PanelError, PanelType};
use pgb_services::Ctx;
use pgb_services::lifecycle::{panel_expired_auto_delete_enabled, panel_expired_grace_days};
use pgb_services::panels::auth::{
    Panel, authenticator, missing_permissions_text, permission_labels, refresh_panel_cookie,
};
use pgb_services::panels::custom_buy::{format_gb_value, panel_custom_buy_settings};
use pgb_services::panels::feature_settings::{compact_feature_settings, feature_settings};
use pgb_services::panels::free_trial::trial_panels;
use pgb_services::payments::support::parse_py_float;
use pgb_services::webapp::panel_settings::{panel_test_duration_days, panel_test_volume_gb};
use pgb_telegram::TgError;
use serde_json::{Map, Value};

use crate::framework::{CallbackEvent, EditBuilder, EditTarget, SendBuilder};
use crate::keyboards::{InlineButton, InlineRows};
use crate::shared::keyboards::panel_buttons::{
    build_panel_admin_settings_buttons, build_panel_list_rows, build_panel_ms_buttons_menu,
    build_panel_time_plans_admin_buttons, build_panel_volume_plans_admin_buttons, panel_ms_buttons_menu_text,
    panel_time_plans_admin_text, panel_volume_plans_admin_text,
};

pub fn is_not_modified(err: &TgError) -> bool {
    err.rpc_name() == Some("MESSAGE_NOT_MODIFIED")
}

pub fn ignore_not_modified(result: Result<(), TgError>) -> Result<(), TgError> {
    match result {
        Err(err) if is_not_modified(&err) => Ok(()),
        other => other,
    }
}

pub fn py_bool(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "True",
        Some(false) => "False",
        None => "None",
    }
}

pub fn active_label(enabled: bool) -> String {
    if enabled {
        tr("admin_panels.status_active", &[])
    } else {
        tr("admin_panels.status_inactive", &[])
    }
}

fn decimal_digit(c: char) -> Option<char> {
    match c {
        '0'..='9' => Some(c),
        '\u{0660}'..='\u{0669}' => char::from_digit(c as u32 - 0x0660, 10),
        '\u{06F0}'..='\u{06F9}' => char::from_digit(c as u32 - 0x06F0, 10),
        _ => None,
    }
}

fn ascii_digits(text: &str) -> String {
    text.chars().map(|c| decimal_digit(c).unwrap_or(c)).collect()
}

pub fn py_float(msg: &str) -> Option<f64> {
    parse_py_float(&ascii_digits(msg)).filter(|value| value.is_finite())
}

pub fn is_number(msg: &str) -> bool {
    py_float(msg).is_some()
}

pub fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| decimal_digit(c).is_some())
}

pub fn digits_value(text: &str) -> Option<i64> {
    if !is_digits(text) {
        return None;
    }
    ascii_digits(text).parse().ok()
}

pub fn normalize_price(text: &str) -> String {
    text.trim()
        .chars()
        .filter(|c| !matches!(c, ',' | '\u{66c}' | '\u{60c}') && !c.is_whitespace())
        .collect()
}

pub fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(pgb_services::payments::support::py_str(other)),
    }
}

pub fn parse_stored_id(value: &Value) -> Option<i64> {
    match value {
        Value::Null | Value::Bool(_) => None,
        Value::Number(number) => number.as_i64(),
        other => {
            let text = value_text(other)?;
            let text = text.trim();
            if text.is_empty() {
                return None;
            }
            text.parse().ok()
        }
    }
}

pub async fn load_panel(ctx: &Ctx, code: i64) -> anyhow::Result<Option<Panels>> {
    Ok(panels_repo::get_panel_by_code(&ctx.app.db, code).await?)
}

pub async fn update_panel(ctx: &Ctx, code: i64, kwargs: Vec<(&str, Value)>) -> anyhow::Result<bool> {
    Ok(panels_repo::update_panel(&ctx.app.db, code, kwargs).await?)
}

pub fn build_panel_summary_block(panel: &Panels) -> String {
    let tunnel = panel
        .tunnel_url
        .clone()
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| tr("admin_panels.not_set", &[]));
    tr(
        "admin_panels.summary",
        &[
            ("name", &panel.name),
            ("code", &panel.code),
            ("type", &panel.kind().label()),
            ("status", &active_label(panel.enable.unwrap_or(false))),
            (
                "service_sale",
                &active_label(panels_repo::panel_shop_sale_flag(panel)),
            ),
            (
                "reseller_sale",
                &active_label(pgb_services::reseller::plan_rules::panel_reseller_sale_flag(
                    panel,
                )),
            ),
            ("url", &panel.base_url),
            ("tunnel_url", &tunnel),
            (
                "login_method",
                &pgb_services::panels::auth::panel_auth_type_label(panel, false),
            ),
        ],
    )
}

pub fn legacy_info_string(panel: &Panels, tunnel_fallback: bool) -> String {
    let tunnel = match panel.tunnel_url.as_deref() {
        Some(url) if !url.is_empty() => url.to_string(),
        Some(url) if !tunnel_fallback => url.to_string(),
        _ if tunnel_fallback => tr("admin_panels.not_set", &[]),
        _ => "None".to_string(),
    };
    tr(
        "admin_panels.summary_short",
        &[
            ("name", &panel.name),
            ("code", &panel.code),
            ("status", &active_label(panel.enable.unwrap_or(false))),
            ("url", &panel.base_url),
            ("tunnel_url", &tunnel),
        ],
    )
}

fn gib(value: Option<i64>) -> String {
    float_repr(py_round_ndigits(value.unwrap_or(0) as f64 / 1_073_741_824.0, 2))
}

fn opt_display<T: ToString>(value: Option<T>) -> String {
    value.map_or_else(|| "None".to_string(), |v| v.to_string())
}

pub fn format_panel_system_status(stats: &SystemStats) -> String {
    tr(
        "admin_panels.server_status",
        &[
            ("version", &stats.version),
            ("mem_total", &gib(stats.mem_total)),
            ("mem_used", &gib(stats.mem_used)),
            ("cpu_cores", &opt_display(stats.cpu_cores)),
            (
                "cpu_usage",
                &stats.cpu_usage.map_or_else(|| "None".to_string(), float_repr),
            ),
            ("total_user", &stats.total_user),
            ("online_users", &stats.online_users),
            ("active_users", &stats.active_users),
            ("on_hold_users", &stats.on_hold_users),
            ("disabled_users", &stats.disabled_users),
            ("expired_users", &stats.expired_users),
            ("limited_users", &stats.limited_users),
            ("incoming_bandwidth", &gib(Some(stats.incoming_bandwidth))),
            ("outgoing_bandwidth", &gib(Some(stats.outgoing_bandwidth))),
        ],
    )
}

pub async fn resolve_panel_server_status(ctx: &Ctx, panel: &Panels) -> String {
    let mut handle = Panel::new(panel.clone());
    let error_message = if panel.cookie.is_empty() {
        tr("admin_panels.cookie_invalid", &[])
    } else {
        let client = authenticator(ctx).client(&handle.auth);
        let admin_username = (!handle.uses_api_key()).then_some(panel.username.as_str());
        match client.get_system_stats(admin_username).await {
            Ok(stats) => return format_panel_system_status(&stats),
            Err(err) => err.to_string(),
        }
    };
    if error_message.contains("401 Unauthorized") && !handle.uses_api_key() {
        return match refresh_panel_cookie(ctx, &mut handle).await {
            Ok(_) => tr("admin_panels.cookie_refreshed", &[]),
            Err(err) => tr("admin_panels.cookie_refresh_failed", &[("error", &err)]),
        };
    }
    tr("admin_panels.server_status_failed", &[("error", &error_message)])
}

pub async fn update_panel_buttons(
    event: &CallbackEvent,
    panel: &Panels,
    info_string: &str,
    server_status: &str,
) -> anyhow::Result<()> {
    let result = event
        .edit(format!(
            "<blockquote expandable>{info_string}</blockquote>\n<blockquote expandable>{server_status}</blockquote>\nCoded By <a href=\"https://github.com/AmirKenzo\">AmirKenzoo</a>"
        ))
        .html()
        .link_preview(false)
        .buttons(build_panel_admin_settings_buttons(panel))
        .await;
    if let Err(err) = result {
        tracing::error!("Error: {err}");
        event
            .answer_text(tr("admin_panels.status_update_failed", &[]))
            .await?;
    }
    Ok(())
}

pub async fn show_panel_ms_buttons_menu(event: &CallbackEvent, panel: &Panels) -> anyhow::Result<()> {
    ignore_not_modified(
        event
            .edit(panel_ms_buttons_menu_text(panel))
            .buttons(build_panel_ms_buttons_menu(panel))
            .link_preview(false)
            .await,
    )?;
    Ok(())
}

pub async fn build_panel_test_settings_content(
    ctx: &Ctx,
    panel: &Panels,
) -> anyhow::Result<(String, InlineRows)> {
    let setting = settings_repo::get_settings(&ctx.app.db).await;
    let offering = trial_panels(ctx, setting.as_deref()).await?;
    let is_test_panel = offering.iter().any(|item| item.code == panel.code);
    let others: Vec<&str> = offering
        .iter()
        .filter(|item| item.code != panel.code)
        .map(|item| item.name.as_str())
        .collect();
    let test_volume = panel_test_volume_gb(panel);
    let test_duration = panel_test_duration_days(panel);
    let test_volume_text = convert_storage(PyNum::Float(test_volume), None, None, true);

    let mut test_server_line = if is_test_panel {
        tr("admin_panels.trial_offered", &[])
    } else {
        tr("admin_panels.trial_not_offered", &[])
    };
    if !others.is_empty() {
        let separator = tr("admin_panels.list_separator", &[]);
        test_server_line.push_str(&tr(
            "admin_panels.other_trial_panels",
            &[("panels", &others.join(&separator))],
        ));
    }
    let text = tr(
        "admin_panels.trial_menu",
        &[
            ("volume", &test_volume_text),
            ("days", &test_duration),
            ("trial_status", &test_server_line),
        ],
    );
    let code = panel.code;
    let mut buttons = vec![
        vec![InlineButton::inline(
            tr(
                "admin_panels.trial_volume_button",
                &[("volume", &test_volume_text)],
            ),
            format!("panel_test_volume:{code}"),
        )],
        vec![InlineButton::inline(
            tr("admin_panels.trial_duration_button", &[("days", &test_duration)]),
            format!("panel_test_duration:{code}"),
        )],
    ];
    if is_test_panel {
        buttons.push(vec![InlineButton::inline(
            tr("admin_panels.disable_trial_button", &[]),
            format!("panel_disable_test_server:{code}"),
        )]);
    } else {
        buttons.push(vec![InlineButton::inline(
            tr("admin_panels.enable_trial_button", &[]),
            format!("panel_set_test_server:{code}"),
        )]);
    }
    buttons.push(vec![InlineButton::inline(
        tr("admin_panels.back_button", &[]),
        format!("panel_info:{code}"),
    )]);
    Ok((text, buttons))
}

pub fn build_panel_expired_delete_content(panel: &Panels) -> (String, InlineRows) {
    let enabled = panel_expired_auto_delete_enabled(panel);
    let grace_days = panel_expired_grace_days(Some(panel));
    let status_line = if enabled {
        tr("admin_panels.auto_delete_status_on", &[("days", &grace_days)])
    } else {
        tr("admin_panels.auto_delete_status_off", &[])
    };
    let text = tr("admin_panels.auto_delete_menu", &[("status", &status_line)]);
    let code = panel.code;
    let buttons = vec![
        vec![InlineButton::inline(
            if enabled {
                tr("admin_panels.disable_auto_delete_button", &[])
            } else {
                tr("admin_panels.enable_auto_delete_button", &[])
            },
            format!("panel_expired_delete_toggle:{code}"),
        )],
        vec![InlineButton::inline(
            tr("admin_panels.grace_days_button", &[("days", &grace_days)]),
            format!("panel_expired_grace:{code}"),
        )],
        vec![InlineButton::inline(
            tr("admin_panels.back_button", &[]),
            format!("panel_info:{code}"),
        )],
    ];
    (text, buttons)
}

pub async fn display_panels(
    ctx: &Ctx,
    user_id: i64,
    current_page: i64,
    edit_message_id: Option<i32>,
) -> anyhow::Result<()> {
    let panels = panels_repo::get_all_panels_reverse(&ctx.app.db).await?;
    let panel_limit = 10_i64;
    if panels.is_empty() {
        SendBuilder::new(ctx.tg.clone(), user_id, tr("admin_panels.no_panels", &[])).await?;
        return Ok(());
    }
    let total_panels = panels.len() as i64;
    let num_pages = (total_panels + panel_limit - 1) / panel_limit;
    let start_index = ((current_page - 1) * panel_limit).clamp(0, total_panels) as usize;
    let end_index = (start_index + panel_limit as usize).min(panels.len());
    let current_panels = &panels[start_index..end_index];
    let mut all_buttons = build_panel_list_rows(&ctx.app.db, current_panels, "panel_info").await;

    let mut navigation = Vec::new();
    if current_page > 1 {
        navigation.push(InlineButton::inline(
            tr("my_services.prev_page", &[]),
            format!("prev:{current_page}"),
        ));
    }
    if current_page < num_pages {
        navigation.push(InlineButton::inline(
            tr("my_services.next_page", &[]),
            format!("next:{current_page}"),
        ));
    }
    if !navigation.is_empty() {
        all_buttons.push(navigation);
    }

    let text = tr("admin_panels.panel_list", &[("count", &total_panels)]);
    match edit_message_id {
        Some(message_id) => {
            EditBuilder::new(
                ctx.tg.clone(),
                EditTarget {
                    chat_id: user_id,
                    message_id,
                },
                Some(text),
            )
            .buttons(all_buttons)
            .await?;
        }
        None => {
            SendBuilder::new(ctx.tg.clone(), user_id, text)
                .buttons(all_buttons)
                .await?;
        }
    }
    Ok(())
}

pub async fn mutate_panel_feature_settings(
    ctx: &Ctx,
    panel_code: i64,
    mutator: impl FnOnce(&mut Map<String, Value>),
) -> anyhow::Result<bool> {
    let Some(panel) = load_panel(ctx, panel_code).await? else {
        return Ok(false);
    };
    let mut settings = feature_settings(&panel);
    mutator(&mut settings);
    let settings = compact_feature_settings(&settings);
    update_panel(
        ctx,
        panel_code,
        vec![("feature_settings", Value::Object(settings))],
    )
    .await
}

pub async fn show_panel_volume_plans_menu(event: &CallbackEvent, panel: &Panels) -> anyhow::Result<()> {
    event
        .edit(panel_volume_plans_admin_text(panel))
        .buttons(build_panel_volume_plans_admin_buttons(panel))
        .await?;
    Ok(())
}

pub async fn show_panel_time_plans_menu(event: &CallbackEvent, panel: &Panels) -> anyhow::Result<()> {
    event
        .edit(panel_time_plans_admin_text(panel))
        .buttons(build_panel_time_plans_admin_buttons(panel))
        .await?;
    Ok(())
}

pub async fn show_panel_custom_buy_menu(event: &CallbackEvent, panel: &Panels) -> anyhow::Result<()> {
    let settings = panel_custom_buy_settings(panel);
    let ready = settings.is_ready();
    let toggle_label = if settings.enabled {
        tr("admin_panels.on", &[])
    } else {
        tr("admin_panels.off", &[])
    };
    let ready_label = if ready {
        tr("admin_panels.custom_buy_ready", &[])
    } else {
        tr("admin_panels.custom_buy_not_ready", &[])
    };
    let text = tr(
        "admin_panels.custom_buy_menu",
        &[
            ("name", &panel.name),
            ("switch", &toggle_label),
            ("state", &ready_label),
            ("price_per_gb", &fmt_int_commas(settings.price_per_gb)),
            ("price_per_day", &fmt_int_commas(settings.price_per_day)),
            ("min_gb", &format_gb_value(settings.min_gb)),
            ("max_gb", &format_gb_value(settings.max_gb)),
            ("min_days", &settings.min_days),
            ("max_days", &settings.max_days),
        ],
    );
    let code = panel.code;
    let buttons = vec![
        vec![InlineButton::inline(
            tr(
                "admin_panels.custom_buy_toggle_button",
                &[("switch", &toggle_label)],
            ),
            format!("panel_custom_buy_toggle:{code}"),
        )],
        vec![InlineButton::inline(
            tr("admin_panels.set_rate_per_gb_button", &[]),
            format!("panel_custom_buy_price_gb:{code}"),
        )],
        vec![InlineButton::inline(
            tr("admin_panels.set_rate_per_day_button", &[]),
            format!("panel_custom_buy_price_day:{code}"),
        )],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            format!("panel_info:{code}"),
        )],
    ];
    event.edit(text).buttons(buttons).await?;
    Ok(())
}

pub async fn show_panel_reseller_capacity_menu(event: &CallbackEvent, panel: &Panels) -> anyhow::Result<()> {
    let text = tr("admin_panels.extra_users_menu", &[("name", &panel.name)]);
    event
        .edit(text)
        .buttons(vec![vec![InlineButton::inline(
            tr("common.back", &[]),
            format!("panel_info:{}", panel.code),
        )]])
        .await?;
    Ok(())
}

pub fn build_group_selection_buttons(
    groups: &[(i64, String)],
    selected_ids: &[i64],
    toggle_data: impl Fn(i64) -> String,
    confirm_data: &str,
    cancel_data: &str,
    select_all_data: Option<&str>,
) -> InlineRows {
    let mut buttons: InlineRows = Vec::new();
    let mut row = Vec::new();
    for (gid, name) in groups {
        let label = if selected_ids.contains(gid) {
            format!("✅ {name}")
        } else {
            name.clone()
        };
        row.push(InlineButton::inline(label, toggle_data(*gid)));
        if row.len() == 2 {
            buttons.push(std::mem::take(&mut row));
        }
    }
    if !row.is_empty() {
        buttons.push(row);
    }
    if let Some(select_all) = select_all_data {
        buttons.push(vec![InlineButton::inline(
            tr("admin_panels.use_all_groups_button", &[]),
            select_all,
        )]);
    }
    buttons.push(vec![
        InlineButton::inline(tr("admin_panels.confirm_button", &[]), confirm_data),
        InlineButton::inline(tr("common.cancel", &[]), cancel_data),
    ]);
    buttons
}

pub fn url_prompt(kind: PanelType) -> String {
    match kind {
        PanelType::PasarGuard => tr("admin_panels.url_prompt", &[]),
        PanelType::Nx => tr("panel_types.nx_url_prompt", &[]),
        PanelType::Xui => tr("panel_types.xui_url_prompt", &[]),
    }
}

pub fn change_url_prompt(panel: &Panels) -> String {
    let key = match panel.kind() {
        PanelType::PasarGuard => "admin_panels.change_url_prompt",
        PanelType::Nx => "panel_types.nx_change_url_prompt",
        PanelType::Xui => "panel_types.xui_change_url_prompt",
    };
    tr(key, &[("url", &panel.base_url)])
}

fn permission_lines(kind: PanelType, permissions: &[&str], mark: &str) -> String {
    let lines: Vec<String> = permission_labels(kind, permissions)
        .iter()
        .map(|label| format!("{mark} `{label}`"))
        .collect();
    lines.join("\n")
}

pub fn token_prompt(kind: PanelType) -> String {
    match kind {
        PanelType::PasarGuard => tr("admin_panels.api_key_prompt", &[]),
        PanelType::Xui => tr(
            "panel_types.xui_token_prompt",
            &[(
                "required",
                &permission_lines(kind, kind.required_permissions(), "✅"),
            )],
        ),
        PanelType::Nx => tr(
            "panel_types.nx_token_prompt",
            &[
                (
                    "required",
                    &permission_lines(kind, kind.required_permissions(), "✅"),
                ),
                (
                    "optional",
                    &permission_lines(kind, kind.optional_permissions(), "➕"),
                ),
            ],
        ),
    }
}

pub fn token_error_text(kind: PanelType, err: &TokenError) -> String {
    match err {
        TokenError::Panel(err) => panel_api_error_text(err),
        TokenError::MissingPermissions(missing) => missing_permissions_text(kind, missing),
    }
}

pub fn panel_api_error_text(err: &PanelError) -> String {
    match err {
        PanelError::Status(http) => match http.status {
            401 => "Error: Unauthorized. Check username/password or API Key.".to_string(),
            403 => "Error: Forbidden (403). Check admin permissions.".to_string(),
            404 => "Error: Panel URL or API path not found (404).".to_string(),
            status => {
                let body: String = http.body.trim().chars().take(200).collect();
                let detail = if body.is_empty() { err.to_string() } else { body };
                format!("HTTP error from panel ({status}): {detail}")
            }
        },
        PanelError::Transport(source) if source.is_timeout() => {
            "Error: Panel connection timed out. Check panel URL and network access.".to_string()
        }
        PanelError::Transport(_) => format!("Error: Could not connect to panel. {err}"),
        PanelError::Decode { .. } => format!("Error: Unexpected panel response format. {err}"),
        _ => format!("Error: {err}"),
    }
}
