use pgb_core::i18n::{fa_with, tr};
use std::fmt::Display;

use pgb_core::Db;
use pgb_core::send_queue::ButtonStyle;
use pgb_domain::models::{KeyboardButton, Panels};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::keyboards;
use pgb_domain::repo::panels::panel_shop_sale_flag;
use pgb_services::Ctx;
use pgb_services::billing::panel_tools::{
    panel_renew_time_add_mode, panel_renew_volume_remaining_mode, panel_webhook_notifications_enabled,
};
use pgb_services::lifecycle::{panel_expired_auto_delete_enabled, panel_expired_grace_days};
use pgb_services::panels::auth::panel_auth_type_label;
use pgb_services::panels::config_import::import_enabled;
use pgb_services::panels::webhooks::has_own_webhook;
use pgb_services::reseller::plan_rules::{panel_reseller_button_enabled, panel_reseller_sale_flag};
use pgb_services::webapp::panel_settings::{
    TimeUpgradePlan, USAGE_CHART_BUTTON, VolumeUpgradePlan, panel_button_enabled, panel_display_mode,
    panel_time_plans, panel_volume_plans,
};

use crate::keyboards::buy::buy_cancel_button;
use crate::keyboards::common::{
    build_telegram_button_style, glass_inline_button, icon_display_label, stored_button_style,
    style_display_label, styled_callback_button,
};
use crate::keyboards::markup::{InlineButton, InlineRows};

pub fn panel_display_keyboard_key(panel_code: impl Display) -> String {
    format!("in.panel.display:{panel_code}")
}

pub const PANEL_MS_BUTTON_TOGGLES: [(&str, &str, &str); 13] = [
    ("zaman", "btn_zaman", "panel_buttons.toggle_time"),
    ("hajm", "btn_hajm", "panel_buttons.toggle_volume"),
    ("tamdid", "btn_tamdid", "panel_buttons.toggle_renew"),
    ("change_sub", "btn_change_sub", "panel_buttons.toggle_change_sub"),
    (
        "other_links",
        "btn_other_links",
        "panel_buttons.toggle_other_links",
    ),
    (
        "change_link",
        "btn_change_link",
        "panel_buttons.toggle_change_link",
    ),
    ("copy_link", "btn_copy_link", "panel_buttons.toggle_copy_link"),
    ("qr", "btn_qr", "panel_buttons.toggle_qr"),
    ("transfer", "btn_transfer", "panel_buttons.toggle_transfer"),
    ("clients", "btn_clients", "panel_buttons.toggle_clients"),
    (
        "usage_chart",
        "btn_usage_chart",
        "panel_buttons.toggle_usage_chart",
    ),
    ("info", "btn_info", "panel_buttons.toggle_info"),
    ("del_service", "btn_del_service", "panel_buttons.toggle_delete"),
];

pub const PANEL_MS_RESELLER_BUTTON_TOGGLES: [(&str, &str); 9] = [
    ("credentials", "panel_buttons.reseller_credentials"),
    ("change_password", "panel_buttons.reseller_password"),
    ("toggle_status", "panel_buttons.reseller_status"),
    ("usage_report", "panel_buttons.reseller_usage_report"),
    ("usage_cap", "panel_buttons.reseller_usage_cap"),
    ("extra_days", "panel_buttons.reseller_extra_days"),
    ("extra_volume", "panel_buttons.reseller_extra_volume"),
    ("buy_user_capacity", "panel_buttons.reseller_extra_users"),
    ("delete", "panel_buttons.reseller_delete"),
];

fn flag(enabled: bool) -> &'static str {
    if enabled { "✅" } else { "❌" }
}

fn panel_ms_btn_flag(panel: &Panels, attr: &str) -> &'static str {
    flag(panel_button_enabled(panel, attr))
}

pub fn panel_ms_buttons_menu_text(panel: &Panels) -> String {
    tr(
        "panel_buttons.service_menu",
        &[("name", &panel.name), ("code", &panel.code)],
    )
}

pub fn build_panel_ms_buttons_menu(panel: &Panels) -> InlineRows {
    let code = panel.code;
    let shown: Vec<_> = PANEL_MS_BUTTON_TOGGLES
        .iter()
        .filter(|(_, attr, _)| *attr != USAGE_CHART_BUTTON || panel.kind().supports_usage_chart())
        .collect();
    let mut rows: InlineRows = shown
        .chunks(2)
        .map(|chunk| {
            chunk
                .iter()
                .map(|(key, attr, label)| {
                    InlineButton::inline(
                        format!("{} ({})", tr(label, &[]), panel_ms_btn_flag(panel, attr)),
                        format!("panel_ms_btn:{key}:{code}"),
                    )
                })
                .collect()
        })
        .collect();
    if panel.kind().supports_resellers() {
        rows.push(vec![InlineButton::inline(
            tr("panel_buttons.reseller_header", &[]),
            format!("panel_ms_reseller_header:{code}"),
        )]);
        for (key, label) in PANEL_MS_RESELLER_BUTTON_TOGGLES {
            rows.push(vec![InlineButton::inline(
                format!(
                    "{} ({})",
                    tr(label, &[]),
                    flag(panel_reseller_button_enabled(panel, key))
                ),
                format!("panel_ms_reseller_btn:{key}:{code}"),
            )]);
        }
    }
    rows.push(vec![glass_inline_button(
        &tr("common.back_to_panel", &[]),
        format!("panel_info:{code}"),
    )]);
    rows
}

pub async fn ensure_panel_display_record(db: &Db, panel: &Panels) {
    let key = panel_display_keyboard_key(panel.code);
    if keyboards::get_button(db, &key).await.is_none() {
        keyboards::set_button_text(
            db,
            &key,
            &panel.name,
            Some(&fa_with("panel_buttons.record_note", &[("name", &panel.name)])),
        )
        .await;
    }
}

pub async fn build_panel_display_button(
    db: &Db,
    panel: &Panels,
    callback_data: impl Into<Vec<u8>>,
) -> InlineButton {
    let key = panel_display_keyboard_key(panel.code);
    let button = keyboards::get_button(db, &key).await;
    let text = keyboards::get_button_text(db, &key, Some(&panel.name)).await;
    styled_callback_button(text, callback_data, stored_button_style(button.as_ref()))
}

pub fn panel_display_config_text(panel: &Panels, button_obj: Option<&KeyboardButton>) -> String {
    let current_text = match button_obj {
        Some(button) if !button.button_text.is_empty() => button.button_text.as_str(),
        _ => panel.name.as_str(),
    };
    let current_style = style_display_label(button_obj.and_then(|button| button.button_style.as_deref()));
    let current_icon = icon_display_label(button_obj.and_then(|button| button.button_icon));
    tr(
        "panel_buttons.display_config",
        &[
            ("name", &panel.name),
            ("code", &panel.code),
            ("text", &current_text),
            ("color", &current_style),
            ("icon", &current_icon),
        ],
    )
}

pub fn create_panel_display_config_submenu(panel_code: impl Display) -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("common.edit_button_text", &[]),
            format!("panel_display_edit_text:{panel_code}"),
        )],
        vec![
            InlineButton::inline(
                tr("common.color_blue", &[]),
                format!("panel_display_color:{panel_code}:primary"),
            ),
            InlineButton::inline(
                tr("common.color_green", &[]),
                format!("panel_display_color:{panel_code}:success"),
            ),
            InlineButton::inline(
                tr("common.color_red", &[]),
                format!("panel_display_color:{panel_code}:danger"),
            ),
            InlineButton::inline("—", format!("panel_display_color:{panel_code}:none")),
        ],
        vec![InlineButton::inline(
            tr("common.premium_icon", &[]),
            format!("panel_display_icon:{panel_code}"),
        )],
        vec![InlineButton::inline(
            tr("common.clear_icon", &[]),
            format!("panel_display_icon_clear:{panel_code}"),
        )],
        vec![InlineButton::inline(
            tr("panel_buttons.reset_to_name", &[]),
            format!("panel_display_reset:{panel_code}"),
        )],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            format!("panel_info:{panel_code}"),
        )],
    ]
}

pub fn build_panel_admin_settings_buttons(panel: &Panels) -> InlineRows {
    let code = panel.code;
    let on = flag(panel.enable.unwrap_or(false));
    let shop_on = flag(panel_shop_sale_flag(panel));
    let reseller_on = flag(panel_reseller_sale_flag(panel));
    let webhook = if panel_webhook_notifications_enabled(panel) {
        "🔔"
    } else {
        "🤖"
    };
    let renew_vol_short = if panel_renew_volume_remaining_mode(panel) {
        tr("panel_buttons.volume_remaining", &[])
    } else {
        tr("panel_buttons.volume_add", &[])
    };
    let renew_time_short = if panel_renew_time_add_mode(panel) {
        tr("panel_buttons.time_after_end", &[])
    } else {
        tr("panel_buttons.time_from_today", &[])
    };
    let display_short = if panel_display_mode(panel) == "duration_first" {
        tr("panel_buttons.display_duration", &[])
    } else {
        tr("panel_buttons.display_classic", &[])
    };
    let expired_delete_short = if panel_expired_auto_delete_enabled(panel) {
        tr(
            "format.days",
            &[("count", &panel_expired_grace_days(Some(panel)))],
        )
    } else {
        tr("common.off", &[])
    };
    let button = |text: String, data: String| InlineButton::inline(text, data);

    let kind = panel.kind();
    let mut sale_row = vec![button(
        tr("panel_buttons.shop_button", &[("state", &shop_on)]),
        format!("panel_toggle_shop_sale:{code}"),
    )];
    if kind.supports_resellers() {
        sale_row.push(button(
            tr("panel_buttons.reseller_button", &[("state", &reseller_on)]),
            format!("panel_toggle_reseller_sale:{code}"),
        ));
    }
    let alerts_action = if has_own_webhook(panel) {
        "panel_webhook_setup"
    } else {
        "panel_webhook_notifications"
    };
    let mut renew_row = vec![button(
        tr("panel_buttons.renew_volume_button", &[("mode", &renew_vol_short)]),
        format!("panel_renew_volume_mode:{code}"),
    )];
    if kind.supports_webhook() {
        renew_row.insert(
            0,
            button(
                tr("panel_buttons.alerts_button", &[("mode", &webhook)]),
                format!("{alerts_action}:{code}"),
            ),
        );
    }

    let mut locations_row = vec![button(
        tr("panel_buttons.locations_button", &[]),
        format!("panel_locations:{code}"),
    )];
    if kind.supports_node_prefixes() {
        locations_row.insert(
            0,
            button(
                tr("panel_buttons.node_prefix_button", &[]),
                format!("panel_node_prefixes:{code}"),
            ),
        );
    }

    let mut rows: InlineRows = vec![
        vec![button(
            tr("panel_buttons.style_button", &[]),
            format!("edit_panel_display:{code}"),
        )],
        vec![button(
            tr("panel_buttons.status_button", &[("state", &on)]),
            format!("panel_toggle_status:{code}"),
        )],
        sale_row,
        vec![button(
            tr("panel_buttons.name_button", &[]),
            format!("change_panel_name:{code}"),
        )],
        vec![button(
            tr(
                "panel_buttons.auth_button",
                &[("type", &panel_auth_type_label(panel, true))],
            ),
            format!("panel_auth_type:{code}"),
        )],
        vec![button(
            tr("panel_buttons.group_button", &[]),
            format!("change_panel_group:{code}"),
        )],
        vec![button(
            tr("panel_buttons.limit_button", &[]),
            format!("panel_user_limit:{code}"),
        )],
        vec![glass_inline_button(
            &tr("panel_buttons.service_buttons_button", &[]),
            format!("panel_ms_buttons:{code}"),
        )],
        vec![button(
            tr("panel_buttons.display_button", &[("mode", &display_short)]),
            format!("panel_display_mode:{code}"),
        )],
        renew_row,
        vec![button(
            tr("panel_buttons.renew_time_button", &[("mode", &renew_time_short)]),
            format!("panel_renew_time_mode:{code}"),
        )],
        vec![
            button(
                tr("panel_buttons.sub_link_button", &[]),
                format!("panel_subscription_link_mode:{code}"),
            ),
            button(
                tr("panel_buttons.single_link_button", &[]),
                format!("panel_single_config_links:{code}"),
            ),
        ],
        locations_row,
        vec![button(
            tr("panel_buttons.trial_button", &[]),
            format!("panel_test_settings:{code}"),
        )],
        vec![button(
            tr(
                "panel_buttons.expired_delete_button",
                &[("state", &expired_delete_short)],
            ),
            format!("panel_expired_delete:{code}"),
        )],
        vec![button(
            tr("panel_buttons.custom_buy_button", &[]),
            format!("panel_custom_buy:{code}"),
        )],
    ];
    if kind.supports_resellers() {
        rows.push(vec![button(
            tr("panel_buttons.extra_users_button", &[]),
            format!("panel_reseller_capacity:{code}"),
        )]);
    }
    rows.push(vec![
        button(
            tr("panel_buttons.volume_plans_button", &[]),
            format!("panel_volume_plans:{code}"),
        ),
        button(
            tr("panel_buttons.time_plans_button", &[]),
            format!("panel_time_plans:{code}"),
        ),
    ]);
    if kind.supports_config_import() {
        rows.push(vec![button(
            tr(
                "panel_buttons.config_import_button",
                &[("state", &flag(import_enabled(panel)))],
            ),
            format!("panel_config_import:{code}"),
        )]);
    }
    if panel.tunnel_url.as_deref().is_some_and(|url| !url.is_empty()) {
        rows.push(vec![button(
            tr("panel_buttons.clear_tunnel_button", &[]),
            format!("clear_panel_tunnel_url:{code}"),
        )]);
    } else {
        rows.push(vec![button(
            tr("panel_buttons.tunnel_button", &[]),
            format!("set_panel_tunnel_url:{code}"),
        )]);
    }
    if kind.supports_resellers() {
        rows.push(vec![button(
            tr("panel_buttons.login_path_button", &[]),
            format!("set_panel_login_path:{code}"),
        )]);
    }
    rows.push(vec![glass_inline_button(
        &tr("panel_buttons.help_button", &[]),
        format!("panel_settings_help:{code}"),
    )]);
    rows.push(vec![button(
        tr("panel_buttons.delete_button", &[]),
        format!("panel_delete:{code}"),
    )]);
    rows.push(vec![button(
        tr("panel_buttons.back_to_list_button", &[]),
        "backPanel_list".to_string(),
    )]);
    rows
}

pub async fn build_panel_list_rows(db: &Db, panels: &[Panels], callback_prefix: &str) -> InlineRows {
    let mut rows = Vec::with_capacity(panels.len());
    for panel in panels {
        rows.push(vec![
            build_panel_display_button(db, panel, format!("{callback_prefix}:{}", panel.code)).await,
        ]);
    }
    rows
}

pub async fn build_buy_panel_rows(
    ctx: &Ctx,
    panels: &[Panels],
    cancel_data: &str,
    columns: usize,
) -> InlineRows {
    let db = &ctx.app.db;
    let mut flat = Vec::with_capacity(panels.len());
    for panel in panels {
        flat.push(build_panel_display_button(db, panel, format!("BuyVPN_{}", panel.code)).await);
    }
    let mut rows: InlineRows = flat
        .chunks(columns.max(1))
        .map(<[InlineButton]>::to_vec)
        .collect();
    rows.push(vec![buy_cancel_button(ctx, cancel_data).await]);
    rows
}

fn format_template(template: &str, fields: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let mut name = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(ch) => name.push(ch),
                        None => return template.to_string(),
                    }
                }
                match fields.iter().find(|(key, _)| *key == name) {
                    Some((_, value)) => out.push_str(value),
                    None => return template.to_string(),
                }
            }
            '}' => return template.to_string(),
            ch => out.push(ch),
        }
    }
    out
}

fn custom_template(display_button_text: Option<&str>) -> Option<&str> {
    display_button_text
        .map(pgb_domain::pyfmt::py_strip)
        .filter(|text| !text.is_empty())
}

pub fn default_volume_upgrade_button_text(plan: &VolumeUpgradePlan) -> String {
    let default = tr("panel_buttons.volume_plan_button", &[]);
    let template = custom_template(plan.display_button_text.as_deref()).unwrap_or(&default);
    let gig = plan.storage_gb.to_py_string();
    let price = fmt_int_commas(plan.price);
    format_template(template, &[("gig", &gig), ("price", &price)])
}

pub fn default_time_upgrade_button_text(plan: &TimeUpgradePlan) -> String {
    let default = tr("panel_buttons.time_plan_button", &[]);
    let template = custom_template(plan.display_button_text.as_deref()).unwrap_or(&default);
    let days = plan.duration_days.to_string();
    let price = fmt_int_commas(plan.price);
    format_template(template, &[("days", &days), ("price", &price)])
}

pub fn resolve_upgrade_plan_button_style(
    button_style: Option<&str>,
    button_icon: Option<i64>,
) -> Option<ButtonStyle> {
    let icon = button_icon.filter(|icon| *icon != 0);
    let style = button_style.filter(|style| !style.is_empty());
    if style.is_none() && icon.is_none() {
        return None;
    }
    build_telegram_button_style(style, icon)
}

fn volume_plan_style(plan: &VolumeUpgradePlan) -> Option<ButtonStyle> {
    resolve_upgrade_plan_button_style(plan.button_style.as_deref(), plan.button_icon)
}

fn time_plan_style(plan: &TimeUpgradePlan) -> Option<ButtonStyle> {
    resolve_upgrade_plan_button_style(plan.button_style.as_deref(), plan.button_icon)
}

pub fn build_volume_upgrade_inline_button(
    plan: &VolumeUpgradePlan,
    service_code: impl Display,
    data_wrapper: Option<&dyn Fn(String) -> String>,
) -> InlineButton {
    let mut callback = format!("upgSize@{service_code}@{}", plan.id);
    if let Some(wrap) = data_wrapper {
        callback = wrap(callback);
    }
    styled_callback_button(
        default_volume_upgrade_button_text(plan),
        callback,
        volume_plan_style(plan),
    )
}

pub fn build_time_upgrade_inline_button(
    plan: &TimeUpgradePlan,
    service_code: impl Display,
    data_wrapper: Option<&dyn Fn(String) -> String>,
) -> InlineButton {
    let mut callback = format!("upgTime@{service_code}@{}", plan.id);
    if let Some(wrap) = data_wrapper {
        callback = wrap(callback);
    }
    styled_callback_button(
        default_time_upgrade_button_text(plan),
        callback,
        time_plan_style(plan),
    )
}

pub fn build_volume_upgrade_tariff_text(plans: &[VolumeUpgradePlan]) -> String {
    let mut lines = vec![tr("panel_buttons.volume_tariff_title", &[]), String::new()];
    for (index, plan) in plans.iter().enumerate() {
        let prefix = if index % 2 == 0 { "🔹" } else { "🔸" };
        lines.push(tr(
            "panel_buttons.volume_tariff_line",
            &[
                ("marker", &prefix),
                ("volume", &plan.storage_gb.to_py_string()),
                ("price", &fmt_int_commas(plan.price)),
            ],
        ));
    }
    lines.push(String::new());
    lines.push(tr("panel_buttons.volume_tariff_ask", &[]));
    lines.join("\n")
}

pub fn build_time_upgrade_tariff_text(plans: &[TimeUpgradePlan]) -> String {
    let mut lines = vec![tr("panel_buttons.time_tariff_title", &[]), String::new()];
    for plan in plans {
        lines.push(tr(
            "panel_buttons.time_tariff_line",
            &[
                ("days", &plan.duration_days),
                ("price", &fmt_int_commas(plan.price)),
            ],
        ));
    }
    lines.push(String::new());
    lines.push(tr("panel_buttons.time_tariff_ask", &[]));
    lines.join("\n")
}

pub fn build_volume_upgrade_select_buttons(
    panel: &Panels,
    service_code: impl Display,
    back_data: impl Into<Vec<u8>>,
    data_wrapper: Option<&dyn Fn(String) -> String>,
) -> InlineRows {
    let mut rows: InlineRows = panel_volume_plans(panel)
        .iter()
        .map(|plan| {
            vec![build_volume_upgrade_inline_button(
                plan,
                &service_code,
                data_wrapper,
            )]
        })
        .collect();
    rows.push(vec![InlineButton::inline(
        tr("common.back_plain", &[]),
        back_data,
    )]);
    rows
}

pub fn build_time_upgrade_select_buttons(
    panel: &Panels,
    service_code: impl Display,
    back_data: impl Into<Vec<u8>>,
    data_wrapper: Option<&dyn Fn(String) -> String>,
) -> InlineRows {
    let mut rows: InlineRows = panel_time_plans(panel)
        .iter()
        .map(|plan| {
            vec![build_time_upgrade_inline_button(
                plan,
                &service_code,
                data_wrapper,
            )]
        })
        .collect();
    rows.push(vec![InlineButton::inline(
        tr("common.back_plain", &[]),
        back_data,
    )]);
    rows
}

pub fn panel_volume_plans_admin_text(panel: &Panels) -> String {
    let plans = panel_volume_plans(panel);
    let mut lines = vec![
        tr("panel_buttons.volume_plans_title", &[("name", &panel.name)]),
        tr("panel_buttons.plans_panel_code", &[("code", &panel.code)]),
        tr("panel_buttons.plans_count", &[("count", &plans.len())]),
        String::new(),
        tr("panel_buttons.volume_plans_order", &[]),
    ];
    if plans.is_empty() {
        lines.push(tr("panel_buttons.volume_plans_empty", &[]));
    }
    lines.join("\n")
}

pub fn panel_time_plans_admin_text(panel: &Panels) -> String {
    let plans = panel_time_plans(panel);
    let mut lines = vec![
        tr("panel_buttons.time_plans_title", &[("name", &panel.name)]),
        tr("panel_buttons.plans_panel_code", &[("code", &panel.code)]),
        tr("panel_buttons.plans_count", &[("count", &plans.len())]),
        String::new(),
        tr("panel_buttons.time_plans_order", &[]),
    ];
    if plans.is_empty() {
        lines.push(tr("panel_buttons.time_plans_empty", &[]));
    }
    lines.join("\n")
}

pub fn build_panel_volume_plans_admin_buttons(panel: &Panels) -> InlineRows {
    let code = panel.code;
    let mut rows: InlineRows = vec![vec![InlineButton::inline(
        tr("panel_buttons.add_volume_plan", &[]),
        format!("panel_add_volume_plan:{code}"),
    )]];
    for plan in panel_volume_plans(panel) {
        rows.push(vec![styled_callback_button(
            default_volume_upgrade_button_text(&plan),
            format!("panel_volume_plan:{code}:{}", plan.id),
            volume_plan_style(&plan),
        )]);
    }
    rows.push(vec![InlineButton::inline(
        tr("common.back_to_panel", &[]),
        format!("panel_info:{code}"),
    )]);
    rows
}

pub fn build_panel_time_plans_admin_buttons(panel: &Panels) -> InlineRows {
    let code = panel.code;
    let mut rows: InlineRows = vec![vec![InlineButton::inline(
        tr("panel_buttons.add_time_plan", &[]),
        format!("panel_add_time_plan:{code}"),
    )]];
    for plan in panel_time_plans(panel) {
        rows.push(vec![styled_callback_button(
            default_time_upgrade_button_text(&plan),
            format!("panel_time_plan:{code}:{}", plan.id),
            time_plan_style(&plan),
        )]);
    }
    rows.push(vec![InlineButton::inline(
        tr("common.back_to_panel", &[]),
        format!("panel_info:{code}"),
    )]);
    rows
}

pub fn panel_volume_plan_info_text(panel: &Panels, plan: &VolumeUpgradePlan) -> String {
    let current_text = default_volume_upgrade_button_text(plan);
    let current_style = style_display_label(plan.button_style.as_deref());
    let current_icon = icon_display_label(plan.button_icon);
    tr(
        "panel_buttons.volume_plan_info",
        &[
            ("id", &plan.id),
            ("name", &panel.name),
            ("code", &panel.code),
            ("volume", &plan.storage_gb.to_py_string()),
            ("price", &fmt_int_commas(plan.price)),
            ("text", &current_text),
            ("color", &current_style),
            ("icon", &current_icon),
        ],
    )
}

pub fn panel_time_plan_info_text(panel: &Panels, plan: &TimeUpgradePlan) -> String {
    let current_text = default_time_upgrade_button_text(plan);
    let current_style = style_display_label(plan.button_style.as_deref());
    let current_icon = icon_display_label(plan.button_icon);
    tr(
        "panel_buttons.time_plan_info",
        &[
            ("id", &plan.id),
            ("name", &panel.name),
            ("code", &panel.code),
            ("days", &plan.duration_days),
            ("price", &fmt_int_commas(plan.price)),
            ("text", &current_text),
            ("color", &current_style),
            ("icon", &current_icon),
        ],
    )
}

pub fn build_panel_volume_plan_info_buttons(panel_code: impl Display, plan_id: i64) -> InlineRows {
    let id = format!("{panel_code}:{plan_id}");
    vec![
        vec![
            InlineButton::inline(
                tr("panel_buttons.edit_volume", &[]),
                format!("panel_edit_volume_storage:{id}"),
            ),
            InlineButton::inline(
                tr("panel_buttons.edit_price", &[]),
                format!("panel_edit_volume_price:{id}"),
            ),
        ],
        vec![InlineButton::inline(
            tr("panel_buttons.edit_display", &[]),
            format!("edit_volume_plan_display:{id}"),
        )],
        vec![InlineButton::inline(
            tr("panel_buttons.delete_plan", &[]),
            format!("panel_delete_volume_plan:{id}"),
        )],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            format!("panel_volume_plans:{panel_code}"),
        )],
    ]
}

pub fn build_panel_time_plan_info_buttons(panel_code: impl Display, plan_id: i64) -> InlineRows {
    let id = format!("{panel_code}:{plan_id}");
    vec![
        vec![
            InlineButton::inline(
                tr("panel_buttons.edit_duration", &[]),
                format!("panel_edit_time_duration:{id}"),
            ),
            InlineButton::inline(
                tr("panel_buttons.edit_price", &[]),
                format!("panel_edit_time_price:{id}"),
            ),
        ],
        vec![InlineButton::inline(
            tr("panel_buttons.edit_display", &[]),
            format!("edit_time_plan_display:{id}"),
        )],
        vec![InlineButton::inline(
            tr("panel_buttons.delete_plan", &[]),
            format!("panel_delete_time_plan:{id}"),
        )],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            format!("panel_time_plans:{panel_code}"),
        )],
    ]
}

pub fn volume_plan_display_config_text(panel: &Panels, plan: &VolumeUpgradePlan) -> String {
    let current_text = default_volume_upgrade_button_text(plan);
    let current_style = style_display_label(plan.button_style.as_deref());
    let current_icon = icon_display_label(plan.button_icon);
    tr(
        "panel_buttons.volume_plan_display",
        &[
            ("id", &plan.id),
            ("name", &panel.name),
            ("text", &current_text),
            ("color", &current_style),
            ("icon", &current_icon),
        ],
    )
}

pub fn time_plan_display_config_text(panel: &Panels, plan: &TimeUpgradePlan) -> String {
    let current_text = default_time_upgrade_button_text(plan);
    let current_style = style_display_label(plan.button_style.as_deref());
    let current_icon = icon_display_label(plan.button_icon);
    tr(
        "panel_buttons.time_plan_display",
        &[
            ("id", &plan.id),
            ("name", &panel.name),
            ("text", &current_text),
            ("color", &current_style),
            ("icon", &current_icon),
        ],
    )
}

fn upgrade_plan_display_submenu(kind: &str, panel_code: impl Display, plan_id: i64) -> InlineRows {
    let id = format!("{panel_code}:{plan_id}");
    vec![
        vec![InlineButton::inline(
            tr("common.edit_button_text", &[]),
            format!("{kind}_plan_btn_edit_text:{id}"),
        )],
        vec![
            InlineButton::inline(
                tr("common.color_blue", &[]),
                format!("{kind}_plan_btn_color:{id}:primary"),
            ),
            InlineButton::inline(
                tr("common.color_green", &[]),
                format!("{kind}_plan_btn_color:{id}:success"),
            ),
            InlineButton::inline(
                tr("common.color_red", &[]),
                format!("{kind}_plan_btn_color:{id}:danger"),
            ),
            InlineButton::inline("—", format!("{kind}_plan_btn_color:{id}:none")),
        ],
        vec![InlineButton::inline(
            tr("common.premium_icon", &[]),
            format!("{kind}_plan_btn_icon:{id}"),
        )],
        vec![InlineButton::inline(
            tr("common.clear_icon", &[]),
            format!("{kind}_plan_btn_icon_clear:{id}"),
        )],
        vec![InlineButton::inline(
            tr("common.reset_display", &[]),
            format!("{kind}_plan_btn_display_reset:{id}"),
        )],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            format!("panel_{kind}_plan:{id}"),
        )],
    ]
}

pub fn create_volume_plan_display_config_submenu(panel_code: impl Display, plan_id: i64) -> InlineRows {
    upgrade_plan_display_submenu("volume", panel_code, plan_id)
}

pub fn create_time_plan_display_config_submenu(panel_code: impl Display, plan_id: i64) -> InlineRows {
    upgrade_plan_display_submenu("time", panel_code, plan_id)
}
