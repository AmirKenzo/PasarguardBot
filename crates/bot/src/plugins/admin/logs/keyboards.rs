use super::states::{
    ALL_LOG_TYPES, BACK_TO_ADMIN_PANEL, BACK_TO_LOG_MANAGEMENT, LOG_LANGUAGE_TOGGLE, LOG_SET_ALL,
    LOG_SHOW_STATUS, LOG_TYPE_PREFIX, SET_ALL_LOG_TYPE,
};
use super::texts::{log_language_text, log_type_label};
use crate::keyboards::common::glass_inline_button;
use crate::keyboards::markup::InlineRows;
use pgb_core::i18n::tr;

pub fn main_menu_buttons(language: &str) -> InlineRows {
    let mut rows: InlineRows = ALL_LOG_TYPES
        .chunks(2)
        .map(|pair| {
            pair.iter()
                .map(|key| glass_inline_button(&log_type_label(key), format!("{LOG_TYPE_PREFIX}{key}")))
                .collect()
        })
        .collect();
    rows.push(vec![glass_inline_button(
        &tr("admin_log_channels.set_all_button", &[]),
        LOG_SET_ALL,
    )]);
    rows.push(vec![glass_inline_button(
        &tr("admin_log_channels.status_button", &[]),
        LOG_SHOW_STATUS,
    )]);
    rows.push(vec![glass_inline_button(
        &log_language_text(language),
        LOG_LANGUAGE_TOGGLE,
    )]);
    rows.push(vec![glass_inline_button(
        &tr("common.back_to_panel", &[]),
        BACK_TO_ADMIN_PANEL,
    )]);
    rows
}

pub fn back_rows() -> InlineRows {
    vec![vec![glass_inline_button(
        &tr("common.back", &[]),
        BACK_TO_LOG_MANAGEMENT,
    )]]
}

pub fn back_button() -> InlineRows {
    back_rows()
}

pub fn back_to_management_button() -> InlineRows {
    vec![vec![glass_inline_button(
        &tr("admin_log_channels.back_to_management_button", &[]),
        BACK_TO_LOG_MANAGEMENT,
    )]]
}

pub fn destination_type_rows(log_type: &str) -> InlineRows {
    vec![
        vec![glass_inline_button(
            &tr("admin_log_channels.channel_button", &[]),
            format!("log_dest_channel:{log_type}"),
        )],
        vec![glass_inline_button(
            &tr("admin_log_channels.supergroup_button", &[]),
            format!("log_dest_supergroup:{log_type}"),
        )],
        vec![glass_inline_button(
            &tr("common.back", &[]),
            BACK_TO_LOG_MANAGEMENT,
        )],
    ]
}

pub fn set_all_destination_rows() -> InlineRows {
    destination_type_rows(SET_ALL_LOG_TYPE)
}
