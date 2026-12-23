use pgb_core::i18n::tr;
use pgb_domain::models::Panels;

use super::states;
use crate::keyboards::markup::{InlineButton, InlineRows};

pub fn panel_selection_buttons(panels: &[Panels]) -> InlineRows {
    let mut rows: InlineRows = panels
        .iter()
        .map(|panel| {
            vec![InlineButton::inline(
                format!("📡 {}", panel.name),
                format!("{}{}", states::BULK_INCREASE_PANEL_PREFIX, panel.code),
            )]
        })
        .collect();
    rows.push(vec![InlineButton::inline(
        tr("admin_bulk.all_panels_button", &[]),
        format!("{}all", states::BULK_INCREASE_PANEL_PREFIX),
    )]);
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        states::BACK_TO_ADMIN_PANEL,
    )]);
    rows
}

pub fn settings_menu_buttons() -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_bulk.set_volume_button", &[]),
            states::BULK_INCREASE_SET_VOLUME,
        )],
        vec![InlineButton::inline(
            tr("admin_bulk.set_time_button", &[]),
            states::BULK_INCREASE_SET_TIME,
        )],
        vec![InlineButton::inline(
            tr("admin_bulk.confirm_button", &[]),
            states::BULK_INCREASE_CONFIRM,
        )],
        vec![InlineButton::inline(
            tr("admin_bulk.cancel_button", &[]),
            states::BULK_INCREASE_CANCEL,
        )],
    ]
}

pub fn volume_input_back_button() -> InlineRows {
    vec![vec![InlineButton::inline(
        tr("common.back", &[]),
        states::BULK_INCREASE_BACK,
    )]]
}

pub fn preflight_buttons() -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_bulk.start_button", &[]),
            states::BULK_INCREASE_APPLY,
        )],
        vec![InlineButton::inline(
            tr("admin_bulk.cancel_button", &[]),
            states::BULK_INCREASE_CANCEL,
        )],
    ]
}
