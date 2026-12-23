use pgb_core::i18n::tr;
use pgb_services::migration::ADAPTERS;

use super::states::{CANCEL_CALLBACK, CONFIRM_CALLBACK, SOURCE_PREFIX};
use crate::keyboards::markup::{InlineButton, InlineRows};

pub fn back_buttons() -> InlineRows {
    vec![vec![InlineButton::inline(
        tr("common.back_to_panel", &[]),
        "back_to_admin_panel",
    )]]
}

pub fn source_buttons() -> InlineRows {
    let mut rows: InlineRows = ADAPTERS
        .iter()
        .map(|adapter| {
            vec![InlineButton::inline(
                adapter.display_name(),
                format!("{SOURCE_PREFIX}{}", adapter.slug),
            )]
        })
        .collect();
    rows.extend(back_buttons());
    rows
}

pub fn confirm_buttons() -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_migration.confirm_button", &[]),
            CONFIRM_CALLBACK,
        )],
        vec![InlineButton::inline(
            tr("admin_migration.cancel_button", &[]),
            CANCEL_CALLBACK,
        )],
    ]
}
