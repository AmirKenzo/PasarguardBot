use pgb_core::i18n::tr;
use pgb_domain::models::ResellerPlan;
use pgb_domain::pyfmt::{fmt_g, fmt_int_commas, py_int, py_slice};
use pgb_domain::repo::{panels as panels_repo, reseller_accounts};
use pgb_services::Ctx;
use pgb_services::billing::reseller_purchase::volume_unit_label;
use pgb_services::reseller::plan_rules::{HOURLY, Need, PER_GB, PER_TB, USAGE, rule_for};

use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::keyboards::registry::style_label;
use crate::plugins::user::reseller::helpers::format_plan_button_text;
use crate::shared::reseller_plan_guides::{
    addon_name, addon_price_field, admin_guide_summary, admin_mode_name, admin_mode_short_name,
    editable_fields, field_label, format_field_value, is_creatable, setup_fee, setup_fee_label,
};

pub fn reseller_plan_main_menu_buttons() -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_reseller_plans.add_plan_button", &[]),
            "ResellerPlanAddPanel",
        )],
        vec![InlineButton::inline(
            tr("admin_reseller_plans.manage_plans_button", &[]),
            "ResellerPlanManagePanel",
        )],
        vec![InlineButton::inline(
            tr("admin_reseller_plans.import_admin_button", &[]),
            "ResellerImportPanel",
        )],
        vec![InlineButton::inline(
            tr("admin_reseller_plans.close_button", &[]),
            "ResellerPlanCancel",
        )],
    ]
}

fn custom_first_line(plan: &ResellerPlan) -> Option<String> {
    let custom = plan.display_button_text.as_deref().unwrap_or("").trim();
    if custom.is_empty() {
        return None;
    }
    Some(custom.split('\n').next().unwrap_or_default().trim().to_string())
}

pub fn reseller_plan_title(plan: &ResellerPlan) -> String {
    custom_first_line(plan).unwrap_or_else(|| admin_mode_short_name(Some(&plan.pricing_mode)))
}

pub fn plan_field_value(plan: &ResellerPlan, field: &str) -> f64 {
    match field {
        "price" => plan.price,
        "unit_price" => plan.unit_price,
        "data_limit" => plan.data_limit as f64,
        "max_users" => plan.max_users as f64,
        "duration" => plan.duration as f64,
        "min_volume" => plan.min_volume,
        "max_volume" => plan.max_volume,
        "addon_day_price" => plan.addon_day_price,
        "addon_gb_price" => plan.addon_gb_price,
        "addon_user_price" => plan.addon_user_price,
        _ => 0.0,
    }
}

pub fn format_reseller_plan_price_short(plan: &ResellerPlan) -> String {
    let unit = fmt_int_commas(py_int(plan.unit_price));
    match plan.pricing_mode.as_str() {
        "fixed" | "unlimited" => {
            let mut parts = vec![tr(
                "admin_reseller_plans.short_price",
                &[("price", &fmt_int_commas(py_int(plan.price)))],
            )];
            if plan.duration != 0 {
                parts.push(tr("admin_reseller_plans.short_days", &[("days", &plan.duration)]));
            }
            parts.join(" · ")
        }
        "hourly" => tr("admin_reseller_plans.short_hour_price", &[("price", &unit)]),
        "per_tb" => tr("admin_reseller_plans.short_tb_price", &[("price", &unit)]),
        "per_gb" => tr("admin_reseller_plans.short_volume_price", &[("price", &unit)]),
        _ => tr("admin_reseller_plans.short_gb_price", &[("price", &unit)]),
    }
}

pub fn format_reseller_plan_list_label(plan: &ResellerPlan) -> String {
    format_reseller_import_plan_button(plan)
}

pub fn format_reseller_import_plan_button(plan: &ResellerPlan) -> String {
    let mode = admin_mode_short_name(Some(&plan.pricing_mode));
    let status = if plan.enable { "✅" } else { "❌" };
    let name = custom_first_line(plan)
        .map(|line| py_slice(&line, 20).to_string())
        .unwrap_or_default();
    let price = format_reseller_plan_price_short(plan);
    if name.is_empty() {
        format!("#{} · {mode} · {price} {status}", plan.id)
    } else {
        format!("#{} {name} · {mode} · {price} {status}", plan.id)
    }
}

pub fn plan_type_text(plan: &ResellerPlan) -> String {
    let name = admin_mode_name(Some(&plan.pricing_mode));
    if is_creatable(Some(&plan.pricing_mode)) {
        name
    } else {
        tr("admin_reseller_plans.edit_only_mode", &[("name", &name)])
    }
}

pub fn plan_values_lines(plan: &ResellerPlan) -> Vec<String> {
    let mode = plan.pricing_mode.as_str();
    let spec = rule_for(Some(mode));
    let mut lines = vec![format!(
        "**💰 {}:** {}",
        field_label(spec.price_field, mode),
        format_field_value("price", Some(plan_field_value(plan, spec.price_field)))
    )];
    if mode == PER_GB || mode == PER_TB {
        lines.push(tr(
            "admin_reseller_plans.line_volume_range",
            &[
                ("min_volume", &fmt_g(plan.min_volume)),
                ("max_volume", &fmt_g(plan.max_volume)),
                ("unit", &volume_unit_label(mode)),
            ],
        ));
    }
    if spec.volume != Need::None || plan.data_limit != 0 {
        lines.push(format!(
            "**📥 {}:** {}",
            field_label("data_limit", mode),
            format_field_value("data_limit", Some(plan.data_limit as f64))
        ));
    }
    lines.push(tr(
        "admin_reseller_plans.line_max_users",
        &[(
            "count",
            &format_field_value("max_users", Some(plan.max_users as f64)),
        )],
    ));
    if spec.duration == Need::Required || plan.duration != 0 {
        lines.push(tr(
            "admin_reseller_plans.line_duration",
            &[(
                "duration",
                &format_field_value("duration", Some(plan.duration as f64)),
            )],
        ));
    }
    if mode == USAGE || mode == HOURLY {
        let fee = setup_fee(Some(plan));
        lines.push(if fee != 0 {
            tr(
                "admin_reseller_plans.line_setup_fee",
                &[("label", &setup_fee_label()), ("price", &fmt_int_commas(fee))],
            )
        } else {
            tr("admin_reseller_plans.line_no_first_payment", &[])
        });
    }
    if !spec.addons.is_empty() {
        lines.push(String::new());
        lines.push(tr("admin_reseller_plans.addons_header", &[]));
        for addon in spec.addons {
            let field = addon_price_field(addon).unwrap_or_default();
            lines.push(format!(
                "• {}: {}",
                addon_name(addon).unwrap_or(addon),
                format_field_value(field, Some(plan_field_value(plan, field)))
            ));
        }
    }
    lines
}

fn style_text(plan: &ResellerPlan, default: &str) -> String {
    match plan.button_style.as_deref() {
        Some("") => tr("common.no_color", &[]),
        style => style_label(style).map_or_else(|| tr(default, &[]), ToString::to_string),
    }
}

fn icon_text(plan: &ResellerPlan) -> String {
    match plan.button_icon {
        Some(icon) if icon != 0 => icon.to_string(),
        _ => tr("common.none", &[]),
    }
}

fn button_text(plan: &ResellerPlan) -> String {
    match plan.display_button_text.as_deref().map(str::trim) {
        Some(text) if !text.is_empty() => text.to_string(),
        _ => format_plan_button_text(plan),
    }
}

pub async fn format_reseller_plan_detail(ctx: &Ctx, plan: &ResellerPlan) -> anyhow::Result<String> {
    let db = &ctx.app.db;
    let panel = panels_repo::get_panel_by_code(db, plan.panel_code).await?;
    let panel_name = panel.map_or_else(|| plan.panel_code.to_string(), |panel| panel.name);
    let role = match plan.role_name.as_deref().filter(|name| !name.is_empty()) {
        Some(name) => name.to_string(),
        None => plan.role_id.to_string(),
    };
    let status = if plan.enable {
        tr("admin_reseller_plans.status_active", &[])
    } else {
        tr("admin_reseller_plans.status_inactive", &[])
    };
    let mut lines = vec![
        tr(
            "admin_reseller_plans.line_title",
            &[("id", &plan.id), ("title", &reseller_plan_title(plan))],
        ),
        tr("admin_reseller_plans.line_panel", &[("name", &panel_name)]),
        tr(
            "admin_reseller_plans.line_mode",
            &[("mode", &plan_type_text(plan))],
        ),
        tr("admin_reseller_plans.line_role", &[("role", &role)]),
        tr("admin_reseller_plans.line_status", &[("status", &status)]),
        String::new(),
    ];
    lines.extend(plan_values_lines(plan));
    lines.push(String::new());
    lines.push(tr(
        "admin_reseller_plans.line_guide",
        &[("guide", &admin_guide_summary(plan))],
    ));
    lines.push(String::new());
    lines.extend([
        tr("admin_reseller_plans.display_header", &[]),
        tr(
            "admin_reseller_plans.display_text",
            &[("text", &button_text(plan))],
        ),
        tr(
            "admin_reseller_plans.display_color",
            &[("color", &style_text(plan, "admin_reseller_plans.default_color"))],
        ),
        tr("admin_reseller_plans.display_icon", &[("icon", &icon_text(plan))]),
    ]);
    let linked = reseller_accounts::count_accounts_by_plan(db, plan.id).await;
    if linked != 0 {
        lines.push(tr("admin_reseller_plans.line_linked", &[("count", &linked)]));
    }
    Ok(lines.join("\n"))
}

pub fn reseller_plan_display_config_text(plan: &ResellerPlan) -> String {
    tr(
        "admin_reseller_plans.display_config",
        &[
            ("id", &plan.id),
            ("text", &button_text(plan)),
            ("color", &style_text(plan, "common.default_color")),
            ("icon", &icon_text(plan)),
        ],
    )
}

pub fn reseller_plan_display_buttons(plan_id: i64, _panel_code: i64) -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("common.edit_button_text", &[]),
            format!("ResellerPlanBtnText_{plan_id}"),
        )],
        vec![
            InlineButton::inline(
                tr("common.color_blue", &[]),
                format!("ResellerPlanBtnColor_{plan_id}:primary"),
            ),
            InlineButton::inline(
                tr("common.color_green", &[]),
                format!("ResellerPlanBtnColor_{plan_id}:success"),
            ),
            InlineButton::inline(
                tr("common.color_red", &[]),
                format!("ResellerPlanBtnColor_{plan_id}:danger"),
            ),
            InlineButton::inline("—", format!("ResellerPlanBtnColor_{plan_id}:none")),
        ],
        vec![InlineButton::inline(
            tr("common.premium_emoji_icon", &[]),
            format!("ResellerPlanBtnIcon_{plan_id}"),
        )],
        vec![InlineButton::inline(
            tr("common.clear_icon", &[]),
            format!("ResellerPlanBtnIconClear_{plan_id}"),
        )],
        vec![InlineButton::inline(
            tr("admin_reseller_plans.reset_display_button", &[]),
            format!("ResellerPlanBtnReset_{plan_id}"),
        )],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            format!("ResellerPlanView_{plan_id}"),
        )],
    ]
}

pub fn edit_button_label(field: &str, mode: &str) -> String {
    let key = match field {
        "price" if mode == USAGE || mode == HOURLY => "admin_reseller_plans.edit_setup_fee",
        "price" => "admin_reseller_plans.edit_price",
        "unit_price" => match mode {
            HOURLY => "reseller_guide.label_hour_price",
            USAGE => "admin_reseller_plans.edit_gb_price",
            _ => "reseller_guide.label_unit_price",
        },
        "data_limit" if rule_for(Some(mode)).volume == Need::Required => "reseller_guide.volume",
        "data_limit" => "admin_reseller_plans.edit_traffic_cap",
        "max_users" => "admin_reseller_plans.edit_max_users",
        "duration" => "admin_reseller_plans.edit_duration",
        "addon_day_price" => "admin_reseller_plans.edit_day_price",
        "addon_gb_price" => "admin_reseller_plans.edit_volume_price",
        "addon_user_price" => "admin_reseller_plans.edit_user_price",
        _ => return field.to_string(),
    };
    tr(key, &[])
}

pub fn plan_manage_buttons(plan: &ResellerPlan) -> InlineRows {
    let plan_id = plan.id;
    let edit_buttons: Vec<InlineButton> = editable_fields(&plan.pricing_mode, Some(plan))
        .into_iter()
        .map(|field| {
            InlineButton::inline(
                format!("✏️ {}", edit_button_label(field, &plan.pricing_mode)),
                format!("ResellerPlanEditField_{plan_id}:{field}"),
            )
        })
        .collect();
    let mut rows: InlineRows = edit_buttons.chunks(2).map(<[_]>::to_vec).collect();
    rows.extend([
        vec![
            InlineButton::inline(
                tr("admin_reseller_plans.toggle_status_button", &[]),
                format!("ResellerPlanToggle_{plan_id}"),
            ),
            InlineButton::inline(
                tr("admin_reseller_plans.display_button", &[]),
                format!("ResellerPlanDisplay_{plan_id}"),
            ),
        ],
        vec![InlineButton::inline(
            tr("admin_reseller_plans.delete_button", &[]),
            format!("ResellerPlanDelete_{plan_id}"),
        )],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            format!("ResellerPlanManage_{}", plan.panel_code),
        )],
    ]);
    rows
}
