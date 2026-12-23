use pgb_core::i18n::{fa_with, tr};
use pgb_domain::models::{ManualAutoApproveRule, ManualCard, Settings};
use pgb_domain::pyfmt::{fmt_fixed_commas, fmt_int_commas};

use super::texts::{auto_card_safe_mode_only, bonus_settings_header, maar_range, sval};
use crate::keyboards::markup::{InlineButton, InlineRows};

fn button(text: impl Into<String>, data: impl Into<Vec<u8>>) -> InlineButton {
    InlineButton::inline(text, data)
}

pub fn back_to_settings_card_button() -> Vec<InlineButton> {
    vec![button(
        tr("admin_payment.back_to_previous", &[]),
        "BackTOSettingsCardToCard",
    )]
}

pub fn back_to_settings_card_row() -> InlineRows {
    vec![vec![button(
        tr("common.back_plain", &[]),
        "BackTOSettingsCardToCard",
    )]]
}

pub fn back_to_bonus_menu_button() -> InlineRows {
    vec![vec![button(tr("common.back_plain", &[]), "bonus_settings_menu")]]
}

fn bonus_row(settings: &Settings, label_key: &str, key: &str, toggle: &str, set: &str) -> Vec<InlineButton> {
    let mark = if settings.flag(&format!("{key}_bonus_enabled")) {
        "✅"
    } else {
        "❌"
    };
    vec![
        button(
            tr(
                label_key,
                &[
                    ("percent", &sval(settings, &format!("{key}_bonus_percent"))),
                    ("mark", &mark),
                ],
            ),
            toggle,
        ),
        button(tr("admin_payment.set_percent_button", &[]), set),
    ]
}

pub fn bonus_settings_buttons(settings: &Settings) -> InlineRows {
    vec![
        bonus_row(
            settings,
            "admin_payment.manual_bonus_button",
            "manual",
            "toggle_manual_bonus",
            "set_manual_bonus_percent",
        ),
        bonus_row(
            settings,
            "admin_payment.auto_bonus_button",
            "auto",
            "toggle_auto_bonus",
            "set_auto_bonus_percent",
        ),
        bonus_row(
            settings,
            "admin_payment.crypto_bonus_button",
            "crypto",
            "toggle_crypto_bonus",
            "set_crypto_bonus_percent",
        ),
        bonus_row(
            settings,
            "admin_payment.stars_bonus_button",
            "stars",
            "toggle_stars_bonus",
            "set_stars_bonus_percent",
        ),
        vec![button(tr("common.back", &[]), "BackTOSettingsCardToCard")],
    ]
}

pub fn get_bonus_settings_menu(settings: &Settings) -> (String, InlineRows) {
    (bonus_settings_header(settings), bonus_settings_buttons(settings))
}

pub fn maar_menu_buttons(rules: &[ManualAutoApproveRule]) -> InlineRows {
    let mut rows: InlineRows = rules
        .iter()
        .map(|rule| {
            vec![button(
                format!(
                    "{} {}",
                    if rule.is_active { "✅" } else { "❌" },
                    maar_range(rule)
                ),
                format!("maar_view:{}", rule.id),
            )]
        })
        .collect();
    rows.push(vec![button(tr("admin_payment.rule_add_button", &[]), "maar_add")]);
    rows.push(vec![button(tr("common.back", &[]), "BackTOSettingsCardToCard")]);
    rows
}

pub fn maar_show_rule_buttons(rule_id: i64, rules: &[ManualAutoApproveRule]) -> anyhow::Result<InlineRows> {
    let idx = rules
        .iter()
        .position(|rule| rule.id == rule_id)
        .ok_or_else(|| anyhow::anyhow!("StopIteration"))?;
    let mut row = Vec::new();
    if idx > 0 {
        row.push(button("⬆️", format!("maar_up:{rule_id}")));
    }
    if idx + 1 < rules.len() {
        row.push(button("⬇️", format!("maar_down:{rule_id}")));
    }
    let mut rows = Vec::new();
    if !row.is_empty() {
        rows.push(row);
    }
    rows.extend([
        vec![
            button(
                tr("admin_payment.rule_min_button", &[]),
                format!("maar_edit_min:{rule_id}"),
            ),
            button(
                tr("admin_payment.rule_max_button", &[]),
                format!("maar_edit_max:{rule_id}"),
            ),
        ],
        vec![
            button(
                tr("admin_payment.rule_delay_button", &[]),
                format!("maar_edit_delay:{rule_id}"),
            ),
            button(
                tr("admin_payment.rule_toggle_button", &[]),
                format!("maar_toggle:{rule_id}"),
            ),
        ],
        vec![button(
            tr("admin_payment.rule_delete_button", &[]),
            format!("maar_delete:{rule_id}"),
        )],
        vec![button(
            tr("admin_payment.rule_list_button", &[]),
            "maar_rules_menu",
        )],
    ]);
    Ok(rows)
}

pub fn maar_add_back_button() -> InlineRows {
    vec![vec![button("🔙", "maar_rules_menu")]]
}

pub fn maar_edit_back_button(rule_id: i64) -> InlineRows {
    vec![vec![button("🔙", format!("maar_view:{rule_id}"))]]
}

pub fn maar_saved_back_button(rule_id: i64) -> InlineRows {
    vec![vec![button(
        tr("common.back_plain", &[]),
        format!("maar_view:{rule_id}"),
    )]]
}

pub fn card_list_buttons(cards: &[ManualCard], callback_prefix: &str, active_marker: bool) -> InlineRows {
    let mut rows: InlineRows = cards
        .iter()
        .map(|card| {
            let marker = if active_marker && card.active == Some(true) {
                " ✅"
            } else {
                ""
            };
            vec![button(
                format!("{} - {}{marker}", card.number, card.name),
                format!("{callback_prefix}:{}", card.id),
            )]
        })
        .collect();
    rows.push(back_to_settings_card_button());
    rows
}

pub fn no_action_balance_button(new_balance: i64) -> InlineRows {
    vec![vec![button(
        fa_with(
            "admin_payment.user_new_balance_button",
            &[("balance", &fmt_int_commas(new_balance))],
        ),
        "no_action",
    )]]
}

pub fn tx_reject_user_balance_button(balance: f64) -> InlineRows {
    vec![vec![button(
        fa_with(
            "admin_payment.user_balance_button",
            &[("balance", &fmt_fixed_commas(balance, 0))],
        ),
        "no_action",
    )]]
}

pub fn crypto_limit_back_button() -> InlineRows {
    vec![vec![button(tr("common.back_plain", &[]), "back_to_settings")]]
}

pub fn sms_webhook_buttons(key_shown: bool) -> InlineRows {
    let toggle = if key_shown {
        button(tr("admin_payment.sms_hide_key_button", &[]), "sms_webhook_menu")
    } else {
        button(
            tr("admin_payment.sms_show_key_button", &[]),
            "sms_webhook_show_key",
        )
    };
    vec![
        vec![toggle],
        vec![button(
            tr("admin_payment.sms_rotate_key_button", &[]),
            "sms_webhook_rotate",
        )],
        vec![
            button(
                tr("admin_payment.sms_forapp_guide_button", &[]),
                "sms_webhook_guide_forapp",
            ),
            button(
                tr("admin_payment.sms_smsforwarder_guide_button", &[]),
                "sms_webhook_guide_smsf",
            ),
        ],
        vec![button(tr("common.back", &[]), "auto_card_menu")],
    ]
}

pub fn sms_webhook_rotate_confirm_buttons() -> InlineRows {
    vec![
        vec![button(
            tr("admin_payment.sms_rotate_confirm_button", &[]),
            "sms_webhook_rotate_confirm",
        )],
        vec![button(tr("common.cancel", &[]), "sms_webhook_menu")],
    ]
}

pub fn sms_webhook_back_row() -> InlineRows {
    vec![vec![button(tr("common.back", &[]), "sms_webhook_menu")]]
}

pub fn auto_card_menu_buttons(settings: &Settings) -> InlineRows {
    let status = if settings.flag("auto_cart") {
        tr("admin_payment.auto_card_on_button", &[])
    } else {
        tr("admin_payment.auto_card_off_button", &[])
    };
    let audience = if auto_card_safe_mode_only(settings) {
        tr("admin_payment.show_to_everyone_button", &[])
    } else {
        tr("admin_payment.show_to_safe_mode_button", &[])
    };
    vec![
        vec![button(status, "toggle_auto_card")],
        vec![button(audience, "toggle_auto_card_visibility")],
        vec![
            button(
                tr("admin_payment.auto_card_holder_button", &[]),
                "chng_auto_card_name",
            ),
            button(
                tr("admin_payment.auto_card_number_button", &[]),
                "chng_auto_card_number",
            ),
        ],
        vec![button(
            tr("admin_payment.auto_card_limits_button", &[]),
            "set_auto_limits",
        )],
        vec![button(
            tr("admin_payment.sms_webhook_button", &[]),
            "sms_webhook_menu",
        )],
        vec![button(tr("common.back", &[]), "BackTOSettingsCardToCard")],
    ]
}

pub fn back_to_auto_card_row() -> InlineRows {
    vec![vec![button(tr("common.back", &[]), "auto_card_menu")]]
}
