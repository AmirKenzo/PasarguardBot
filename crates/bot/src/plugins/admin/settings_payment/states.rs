pub const SETTINGS_CARD_TO_CARD_STEP: &str = "SettingsCardToCard";

pub const EXACT_CALLBACKS: [&str; 32] = [
    "add_manual_card",
    "select_active_card",
    "delete_manual_card",
    "toggle_manual_auto_confirm",
    "toggle_manual_card_random_mode",
    "toggle_manual_card_visibility",
    "maar_rules_menu",
    "maar_add",
    "set_manual_limits",
    "set_auto_limits",
    "set_crypto_limits",
    "set_reseller_min_wallet",
    "bonus_settings_menu",
    "toggle_manual_bonus",
    "toggle_auto_bonus",
    "toggle_stars_bonus",
    "toggle_crypto_bonus",
    "set_manual_bonus_percent",
    "set_auto_bonus_percent",
    "set_stars_bonus_percent",
    "set_crypto_bonus_percent",
    "chng_auto_card_number",
    "chng_auto_card_name",
    "auto_card_menu",
    "toggle_auto_card",
    "toggle_auto_card_visibility",
    "sms_webhook_menu",
    "sms_webhook_show_key",
    "sms_webhook_rotate",
    "sms_webhook_rotate_confirm",
    "sms_webhook_guide_forapp",
    "sms_webhook_guide_smsf",
];

pub const PREFIXES: [&str; 11] = [
    "set_active_card:",
    "remove_card:",
    "maar_view:",
    "maar_toggle:",
    "maar_delete:",
    "maar_up:",
    "maar_down:",
    "maar_edit_min:",
    "maar_edit_max:",
    "maar_edit_delay:",
    "BackTOSettingsCardToCard",
];

pub const REVIEW_PREFIXES: [&str; 2] = ["confirm_transaction", "reject_transaction"];

pub fn is_settings_payment_callback(data: &str) -> bool {
    EXACT_CALLBACKS.contains(&data) || PREFIXES.iter().any(|prefix| data.starts_with(prefix))
}
