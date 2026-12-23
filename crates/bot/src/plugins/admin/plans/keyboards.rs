use crate::keyboards::markup::{InlineButton, InlineRows};
use pgb_core::i18n::tr;

pub fn plan_main_menu_rows() -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_plans.add_plan_button", &[]),
            "PlanAddSelectPanel",
        )],
        vec![InlineButton::inline(
            tr("admin_plans.manage_plans_button", &[]),
            "PlanManageSelectPanel",
        )],
        vec![InlineButton::inline(
            tr("admin_plans.close_menu_button", &[]),
            "DataCancelPlans",
        )],
    ]
}

pub fn back_pair(back_data: &str) -> InlineRows {
    vec![vec![
        InlineButton::inline(tr("admin_plans.back_to_menu_button", &[]), "BackToPlanMainMenu"),
        InlineButton::inline(tr("common.back", &[]), back_data),
    ]]
}

pub fn plan_type_rows(back_data: String) -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_plans.volume_plan_button", &[]),
            "PlanType_volume",
        )],
        vec![InlineButton::inline(
            tr("admin_plans.fair_usage_plan_button", &[]),
            "PlanType_fair_usage",
        )],
        vec![InlineButton::inline(
            tr("admin_plans.unlimited_plan_button", &[]),
            "PlanType_unlimited_volume",
        )],
        vec![InlineButton::inline(tr("common.back", &[]), back_data)],
    ]
}

pub fn reset_strategy_rows() -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_plans.reset_day_button", &[]),
            "ResetStrategy_day",
        )],
        vec![InlineButton::inline(
            tr("admin_plans.reset_week_button", &[]),
            "ResetStrategy_week",
        )],
        vec![InlineButton::inline(
            tr("admin_plans.reset_month_button", &[]),
            "ResetStrategy_month",
        )],
        vec![InlineButton::inline(
            tr("admin_plans.reset_year_button", &[]),
            "ResetStrategy_year",
        )],
        vec![InlineButton::inline(tr("common.back", &[]), "BackToPlanType")],
    ]
}

pub fn back_row(data: impl Into<Vec<u8>>) -> InlineRows {
    vec![vec![InlineButton::inline(tr("common.back", &[]), data)]]
}
