use pgb_core::i18n::{fa_with, tr};
use std::collections::HashSet;

use pgb_domain::models::Wallet;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::wallets as wallet_repo;
use pgb_services::Ctx;

use super::states::{
    BACK_TO_ADMIN_PANEL_CALLBACK, BACK_TO_SETTINGS_CARD_CALLBACK, WALLET_MANAGEMENT_CALLBACK,
};
use super::texts::head_chars;
use crate::keyboards::common::glass_inline_button;
use crate::keyboards::markup::{InlineButton, InlineRows};

const WALLET_TYPES: [(&str, &str); 7] = [
    ("TRX", "🟢 TRX (Tron)"),
    ("USDT-TRC20", "💵 USDT-TRC20"),
    ("USDT-TON", "💵 USDT-TON"),
    ("USDT-BEP20", "💵 USDT-BEP20"),
    ("POL", "🟣 POL (Polygon)"),
    ("TON", "🔵 TON (Toncoin)"),
    ("NANO", "🔷 XNO (Nano)"),
];

pub async fn wallets_menu_buttons(ctx: &Ctx) -> InlineRows {
    let wallets = wallet_repo::get_all_wallets(&ctx.app.db).await;
    let mut buttons = vec![vec![InlineButton::inline(
        tr("admin_wallets.add_wallet_button", &[]),
        "add_wallet",
    )]];
    if !wallets.is_empty() {
        buttons.push(vec![InlineButton::inline(
            tr("admin_wallets.list_wallets_button", &[]),
            "list_wallets",
        )]);
        buttons.push(vec![InlineButton::inline(
            tr("admin_wallets.edit_wallet_button", &[]),
            "edit_wallet_menu",
        )]);
        buttons.push(vec![InlineButton::inline(
            tr("admin_wallets.delete_wallet_button", &[]),
            "delete_wallet_menu",
        )]);
    }
    buttons.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        BACK_TO_SETTINGS_CARD_CALLBACK,
    )]);
    buttons
}

pub fn wallet_management_back_button() -> InlineRows {
    vec![vec![InlineButton::inline(
        tr("common.back", &[]),
        WALLET_MANAGEMENT_CALLBACK,
    )]]
}

fn type_taken(existing: &HashSet<String>, wallet_type: &str) -> bool {
    existing.iter().any(|t| t.to_uppercase() == wallet_type)
}

pub fn wallet_type_buttons(existing_types: &HashSet<String>) -> InlineRows {
    WALLET_TYPES
        .iter()
        .filter(|(key, _)| !type_taken(existing_types, key))
        .map(|(key, label)| vec![InlineButton::inline(*label, format!("select_wallet_type:{key}"))])
        .collect()
}

pub fn edit_wallet_type_buttons(
    wallet_id: i64,
    existing_types: &HashSet<String>,
    current_type: &str,
) -> InlineRows {
    let mut buttons = vec![vec![InlineButton::inline(
        tr(
            "admin_wallets.current_type_button",
            &[("wallet_type", &current_type)],
        ),
        format!("edit_select_wallet_type:{wallet_id}:{current_type}"),
    )]];
    for (key, label) in WALLET_TYPES {
        if !type_taken(existing_types, key) && current_type != key {
            buttons.push(vec![InlineButton::inline(
                label,
                format!("edit_select_wallet_type:{wallet_id}:{key}"),
            )]);
        }
    }
    buttons.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        WALLET_MANAGEMENT_CALLBACK,
    )]);
    buttons
}

pub fn wallet_action_list_buttons(wallets: &[Wallet], action_prefix: &str) -> InlineRows {
    let mut buttons: InlineRows = wallets
        .iter()
        .map(|wallet| {
            vec![InlineButton::inline(
                format!("{} - {}...", wallet.r#type, head_chars(&wallet.address, 30)),
                format!("{action_prefix}:{}", wallet.id),
            )]
        })
        .collect();
    buttons.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        WALLET_MANAGEMENT_CALLBACK,
    )]);
    buttons
}

pub fn user_new_balance_button(new_amount: i64) -> InlineRows {
    vec![vec![InlineButton::inline(
        fa_with(
            "admin_wallets.user_new_balance_button",
            &[("balance", &fmt_int_commas(new_amount))],
        ),
        "no_action",
    )]]
}

pub fn group_charge_menu_buttons() -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_wallets.all_users_button", &[]),
            "group_charge:all",
        )],
        vec![InlineButton::inline(
            tr("admin_wallets.active_service_users_button", &[]),
            "group_charge:active_service",
        )],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            BACK_TO_ADMIN_PANEL_CALLBACK,
        )],
    ]
}

pub fn group_reset_menu_buttons() -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_wallets.all_users_button", &[]),
            "group_reset:all",
        )],
        vec![InlineButton::inline(
            tr("admin_wallets.active_service_users_button", &[]),
            "group_reset:active_service",
        )],
        vec![InlineButton::inline(
            tr("common.back", &[]),
            BACK_TO_ADMIN_PANEL_CALLBACK,
        )],
    ]
}

pub fn group_charge_confirm_buttons(charge_type: &str, amount: i64) -> InlineRows {
    vec![
        vec![glass_inline_button(
            &tr("admin_wallets.confirm_button", &[]),
            format!("group_charge_confirm:{charge_type}:{amount}"),
        )],
        vec![glass_inline_button(
            &tr("admin_wallets.reject_button", &[]),
            "group_charge_cancel",
        )],
    ]
}

pub fn group_reset_confirm_buttons(reset_type: &str) -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("admin_wallets.confirm_button", &[]),
            format!("group_reset_confirm:{reset_type}"),
        )],
        vec![InlineButton::inline(
            tr("admin_wallets.reject_button", &[]),
            "group_reset_cancel",
        )],
    ]
}

pub fn group_charge_back_button() -> InlineRows {
    vec![vec![InlineButton::inline(
        tr("common.back", &[]),
        BACK_TO_ADMIN_PANEL_CALLBACK,
    )]]
}
