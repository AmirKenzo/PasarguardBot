use pgb_core::i18n::tr;
use pgb_core::send_queue::ButtonStyle;
use pgb_domain::format::PyNum;
use pgb_domain::format::conversions::convert_storage;
use pgb_domain::models::{Panels, Plan};
use pgb_domain::pyfmt::{float_repr, fmt_fixed_commas, fmt_int_commas, is_integer, py_int};
use pgb_services::webapp::panel_settings::panel_display_mode;

use crate::keyboards::common::{
    build_telegram_button_style, icon_display_label, style_display_label, styled_callback_button,
};
use crate::keyboards::markup::{InlineButton, InlineRows};

fn format_storage_number(storage: f64) -> String {
    if is_integer(storage) {
        py_int(storage).to_string()
    } else {
        float_repr(storage)
    }
}

pub fn build_default_admin_plan_list_text(plan: &Plan) -> String {
    let type_label = match plan.plan_type.as_str() {
        "unlimited_volume" => tr("format.usage_unlimited", &[]),
        "fair_usage" => tr("plan_buttons.type_fair_usage", &[]),
        _ => tr("plan_buttons.type_volume", &[]),
    };
    let duration_text = match plan.duration {
        0 => tr("shop.unlimited_duration", &[]),
        days => tr("format.days", &[("count", &days)]),
    };
    tr(
        "plan_buttons.admin_list_item",
        &[
            ("volume", &format_storage_number(plan.storage)),
            ("price", &fmt_int_commas(py_int(plan.price))),
            ("duration", &duration_text),
            ("type", &type_label),
        ],
    )
}

fn custom_text(plan: &Plan) -> Option<&str> {
    plan.display_button_text
        .as_deref()
        .filter(|text| !text.is_empty())
}

pub fn build_plan_admin_list_button(
    plan: &Plan,
    callback_data: impl Into<Vec<u8>>,
    persian_digits: Option<&dyn Fn(&str) -> String>,
) -> InlineButton {
    let text = match custom_text(plan) {
        Some(text) => text.to_string(),
        None => {
            let text = build_default_admin_plan_list_text(plan);
            match persian_digits {
                Some(convert) => convert(&text),
                None => text,
            }
        }
    };
    styled_callback_button(text, callback_data, resolve_plan_button_style(plan))
}

pub fn build_default_plan_button_text(plan: &Plan, display_mode: &str, context: &str) -> String {
    let plan_name = convert_storage(
        PyNum::Float(plan.storage),
        Some(&plan.plan_type),
        Some(&plan.data_limit_reset_strategy),
        true,
    );
    let ip_limit = plan.ip_limit;
    let duration_text = match plan.duration {
        0 => tr("shop.unlimited_duration", &[]),
        days => tr("plan_buttons.days_joined", &[("days", &days)]),
    };
    let thousands = fmt_fixed_commas((plan.price / 1000.0).floor(), 0);
    let price_text = if context == "buy" {
        tr("plan_buttons.price_thousands", &[("price", &thousands)])
    } else {
        tr("plan_buttons.price_toman", &[("price", &thousands)])
    };

    if context == "tamdid" {
        return if ip_limit > 0 {
            tr(
                "plan_buttons.renewal_with_ip",
                &[
                    ("plan", &plan_name),
                    ("duration", &duration_text),
                    ("ip_limit", &ip_limit),
                    ("price", &price_text),
                ],
            )
        } else {
            format!("🗳 {plan_name} - {duration_text} - {price_text}")
        };
    }

    match (display_mode == "classic", ip_limit > 0) {
        (true, true) => tr(
            "plan_buttons.classic_with_ip",
            &[
                ("plan", &plan_name),
                ("duration", &duration_text),
                ("ip_limit", &ip_limit),
                ("price", &price_text),
            ],
        ),
        (true, false) => format!("🗳 {plan_name} {duration_text} {price_text}"),
        (false, true) => tr(
            "plan_buttons.with_ip",
            &[
                ("plan", &plan_name),
                ("ip_limit", &ip_limit),
                ("price", &price_text),
            ],
        ),
        (false, false) => format!("🗳 {plan_name} {price_text}"),
    }
}

pub fn resolve_plan_button_style(plan: &Plan) -> Option<ButtonStyle> {
    let style = plan.button_style.as_deref().filter(|style| !style.is_empty());
    if style.is_none() && plan.button_icon.is_none() {
        return None;
    }
    build_telegram_button_style(style, plan.button_icon)
}

pub fn plan_has_display_override(plan: &Plan) -> bool {
    custom_text(plan).is_some()
        || plan.button_style.is_some()
        || plan.button_icon.is_some_and(|icon| icon != 0)
}

fn plan_display_mode(panel: Option<&Panels>) -> String {
    panel.map_or_else(|| "classic".to_string(), panel_display_mode)
}

pub fn build_plan_inline_button(
    plan: &Plan,
    panel: Option<&Panels>,
    callback_data: impl Into<Vec<u8>>,
    context: &str,
) -> InlineButton {
    let text = match custom_text(plan) {
        Some(text) => text.to_string(),
        None => build_default_plan_button_text(plan, &plan_display_mode(panel), context),
    };
    styled_callback_button(text, callback_data, resolve_plan_button_style(plan))
}

pub fn plan_display_config_text(plan: &Plan, panel: Option<&Panels>) -> String {
    let current_text = match custom_text(plan) {
        Some(text) => text.to_string(),
        None => build_default_plan_button_text(plan, &plan_display_mode(panel), "buy"),
    };
    let current_style = style_display_label(plan.button_style.as_deref());
    let current_icon = icon_display_label(plan.button_icon);
    tr(
        "plan_buttons.display_config",
        &[
            ("id", &plan.id),
            ("text", &current_text),
            ("color", &current_style),
            ("icon", &current_icon),
        ],
    )
}

pub fn create_plan_display_config_submenu(plan_id: i64, current_page: i64) -> InlineRows {
    let id = format!("{plan_id}:{current_page}");
    vec![
        vec![InlineButton::inline(
            tr("common.edit_button_text", &[]),
            format!("plan_btn_edit_text:{id}"),
        )],
        vec![
            InlineButton::inline(
                tr("common.color_blue", &[]),
                format!("plan_btn_color:{id}:primary"),
            ),
            InlineButton::inline(
                tr("common.color_green", &[]),
                format!("plan_btn_color:{id}:success"),
            ),
            InlineButton::inline(tr("common.color_red", &[]), format!("plan_btn_color:{id}:danger")),
            InlineButton::inline("—", format!("plan_btn_color:{id}:none")),
        ],
        vec![InlineButton::inline(
            tr("common.premium_emoji_icon", &[]),
            format!("plan_btn_icon:{id}"),
        )],
        vec![InlineButton::inline(
            tr("common.clear_icon", &[]),
            format!("plan_btn_icon_clear:{id}"),
        )],
        vec![InlineButton::inline(
            tr("common.reset_display", &[]),
            format!("plan_btn_display_reset:{id}"),
        )],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            format!("plan_info:{id}"),
        )],
    ]
}
