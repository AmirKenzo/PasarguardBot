use pgb_core::i18n::{I18n, Placeholder, fa_with, tr};
use pgb_domain::models::Wallet;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_services::LogText;

const REQUIRED_KEY_TYPES: [&str; 2] = ["USDT-BEP20", "POL"];

pub fn wallet_address_prompt(wallet_type: &str) -> String {
    tr("admin_wallets.address_prompt", &[("wallet_type", &wallet_type)])
}

pub fn wallet_duplicate_error(wallet_type: &str) -> String {
    tr("admin_wallets.wallet_duplicate", &[("wallet_type", &wallet_type)])
}

pub fn wallet_added_success(wallet_type: &str) -> String {
    tr("admin_wallets.wallet_added", &[("wallet_type", &wallet_type)])
}

pub fn wallet_type_select_prompt(current_type: &str) -> String {
    tr("admin_wallets.select_new_type", &[("wallet_type", &current_type)])
}

pub fn wallet_type_change_blocked(wallet_type: &str) -> String {
    tr(
        "admin_wallets.type_change_blocked",
        &[("wallet_type", &wallet_type)],
    )
}

pub fn wallet_updated_success(wallet_type: &str) -> String {
    tr("admin_wallets.wallet_updated", &[("wallet_type", &wallet_type)])
}

pub fn wallet_deleted_inline(wallet_type: &str) -> String {
    tr(
        "admin_wallets.wallet_deleted_inline",
        &[("wallet_type", &wallet_type)],
    )
}

pub fn requires_api_key(wallet_type: &str) -> bool {
    REQUIRED_KEY_TYPES.contains(&wallet_type.to_uppercase().as_str())
}

fn api_key_source(key: &str) -> Option<(&'static str, &'static str)> {
    match key {
        "TRX" | "USDT-TRC20" => Some(("TronScan", "https://tronscan.org/#/myaccount/apiKeys")),
        "TON" | "USDT-TON" => Some(("TonConsole (TonAPI)", "https://tonconsole.com/")),
        "USDT-BEP20" => Some(("MegaNode / NodeReal", "https://nodereal.io/meganode")),
        "POL" => Some(("Alchemy (Polygon)", "https://dashboard.alchemy.com/")),
        _ => None,
    }
}

pub fn wallet_api_key_prompt(wallet_type: &str) -> String {
    let kind = wallet_type.to_uppercase();
    let required = requires_api_key(&kind);
    let skip_hint = if required {
        tr("admin_wallets.api_key_send", &[])
    } else {
        tr("admin_wallets.api_key_send_or_skip", &[])
    };
    let Some((provider, url)) = api_key_source(&kind) else {
        return tr(
            "admin_wallets.api_key_prompt",
            &[("wallet_type", &kind), ("skip_hint", &skip_hint)],
        );
    };
    let required_note = if required {
        format!(
            "\n\n{}",
            tr("admin_wallets.api_key_required", &[("wallet_type", &kind)])
        )
    } else {
        String::new()
    };
    tr(
        "admin_wallets.api_key_prompt_with_source",
        &[
            ("wallet_type", &kind),
            ("required_note", &required_note),
            ("provider", &provider),
            ("url", &url),
            ("skip_hint", &skip_hint),
        ],
    )
}

pub fn wallet_api_key_edit_prompt(wallet_type: &str, api_key_status: &str) -> String {
    format!(
        "{}\n\n{}",
        wallet_api_key_prompt(wallet_type),
        tr("admin_wallets.api_key_status", &[("status", &api_key_status)])
    )
}

fn has_api_key(wallet: &Wallet) -> bool {
    wallet.api_key.as_deref().is_some_and(|key| !key.is_empty())
}

pub fn head_chars(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

pub fn wallet_menu_line(wallet: &Wallet) -> String {
    tr(
        "admin_wallets.menu_wallet",
        &[
            ("type", &wallet.r#type),
            ("address", &head_chars(&wallet.address, 20)),
            ("status", &wallet_api_status(wallet)),
        ],
    )
}

pub fn wallet_list_entry(wallet: &Wallet) -> String {
    tr(
        "admin_wallets.list_wallet",
        &[
            ("type", &wallet.r#type),
            ("id", &wallet.id),
            ("address", &wallet.address),
            ("mark", &(if has_api_key(wallet) { "✅" } else { "❌" })),
        ],
    )
}

pub fn wallet_api_status(wallet: &Wallet) -> String {
    if has_api_key(wallet) {
        tr("admin_wallets.api_key_set", &[])
    } else {
        tr("admin_wallets.api_key_not_set", &[])
    }
}

pub fn wallet_edit_text(wallet: &Wallet) -> String {
    tr(
        "admin_wallets.edit_wallet_address",
        &[
            ("type", &wallet.r#type),
            ("address", &wallet.address),
            ("status", &wallet_api_status(wallet)),
        ],
    )
}

pub fn balance_added_admin_message(username: &str, amount: i64, new_amount: i64) -> String {
    tr(
        "admin_wallets.balance_added_admin",
        &[
            ("user_id", &username),
            ("amount", &fmt_int_commas(amount)),
            ("balance", &fmt_int_commas(new_amount)),
        ],
    )
}

pub fn balance_added_user_message(username: &str, amount: i64, new_amount: i64) -> String {
    fa_with(
        "admin_wallets.balance_added_user",
        &[
            ("user_id", &username),
            ("amount", &fmt_int_commas(amount)),
            ("balance", &fmt_int_commas(new_amount)),
        ],
    )
}

pub fn balance_deducted_admin_message(username: &str, amount: i64, new_amount: i64) -> String {
    tr(
        "admin_wallets.balance_deducted_admin",
        &[
            ("user_id", &username),
            ("amount", &fmt_int_commas(amount)),
            ("balance", &fmt_int_commas(new_amount)),
        ],
    )
}

pub fn balance_deducted_user_message(username: &str, amount: i64, new_amount: i64) -> String {
    fa_with(
        "admin_wallets.balance_deducted_user",
        &[
            ("user_id", &username),
            ("amount", &fmt_int_commas(amount)),
            ("balance", &fmt_int_commas(new_amount)),
        ],
    )
}

pub fn group_charge_confirmation(user_type_text: &str, amount: i64) -> String {
    tr(
        "admin_wallets.group_charge_confirm",
        &[("users", &user_type_text), ("amount", &fmt_int_commas(amount))],
    )
}

pub fn group_charge_amount_prompt(user_type_text: &str) -> String {
    tr(
        "admin_wallets.group_charge_amount_prompt",
        &[("users", &user_type_text)],
    )
}

pub fn group_charge_processing(user_type_text: &str, user_count: i64, amount: i64) -> String {
    tr(
        "admin_wallets.group_charge_processing",
        &[
            ("users", &user_type_text),
            ("user_count", &user_count),
            ("amount", &fmt_int_commas(amount)),
        ],
    )
}

pub fn users_log_key(kind: &str) -> &'static str {
    if kind == "all" {
        "admin_logs.all_users"
    } else {
        "admin_logs.active_service_users"
    }
}

fn log_about_users(key: &str, users_key: &str, placeholders: &[Placeholder<'_>]) -> LogText {
    let i18n = I18n::global();
    let render = |lang: &str| {
        let users = i18n.t(users_key, Some(lang), &[]);
        let mut placeholders = placeholders.to_vec();
        placeholders.push(("users", &users));
        i18n.t(key, Some(lang), &placeholders)
    };
    LogText::new(render("fa"), render("en"))
}

pub struct ChargeSummary<'a> {
    pub user_type_text: &'a str,
    pub total_users: i64,
    pub success_count: i64,
    pub failed_count: i64,
    pub amount: i64,
    pub total_charged: i64,
}

pub fn group_charge_result(s: &ChargeSummary<'_>) -> String {
    tr(
        "admin_wallets.group_charge_result",
        &[
            ("users", &s.user_type_text),
            ("total_users", &s.total_users),
            ("success_count", &s.success_count),
            ("failed_count", &s.failed_count),
            ("amount", &fmt_int_commas(s.amount)),
            ("total_charged", &fmt_int_commas(s.total_charged)),
        ],
    )
}

pub fn group_charge_log_message(admin_id: i64, users_key: &str, s: &ChargeSummary<'_>) -> LogText {
    log_about_users(
        "admin_logs.group_charge",
        users_key,
        &[
            ("admin_id", &admin_id),
            ("total_users", &s.total_users),
            ("success_count", &s.success_count),
            ("failed_count", &s.failed_count),
            ("amount", &fmt_int_commas(s.amount)),
            ("total_charged", &fmt_int_commas(s.total_charged)),
        ],
    )
}

pub fn group_charge_users_error(error_text: &str) -> String {
    tr(
        "admin_wallets.group_charge_users_failed",
        &[("error", &error_text)],
    )
}

pub fn group_reset_confirmation(user_type_text: &str, tested_count: usize, reset_count: usize) -> String {
    tr(
        "admin_wallets.group_reset_confirm",
        &[
            ("users", &user_type_text),
            ("tested_count", &tested_count),
            ("reset_count", &reset_count),
        ],
    )
}

pub fn group_reset_processing(user_type_text: &str, tested_count: usize, reset_count: usize) -> String {
    tr(
        "admin_wallets.group_reset_processing",
        &[
            ("users", &user_type_text),
            ("tested_count", &tested_count),
            ("reset_count", &reset_count),
        ],
    )
}

pub struct ResetSummary<'a> {
    pub user_type_text: &'a str,
    pub tested_count: usize,
    pub reset_count: usize,
    pub success_count: usize,
    pub failed_count: usize,
}

pub fn group_reset_result(s: &ResetSummary<'_>) -> String {
    tr(
        "admin_wallets.group_reset_result",
        &[
            ("users", &s.user_type_text),
            ("tested_count", &s.tested_count),
            ("reset_count", &s.reset_count),
            ("success_count", &s.success_count),
            ("failed_count", &s.failed_count),
        ],
    )
}

pub fn group_reset_log_message(admin_id: i64, users_key: &str, s: &ResetSummary<'_>) -> LogText {
    log_about_users(
        "admin_logs.group_trial_reset",
        users_key,
        &[
            ("admin_id", &admin_id),
            ("tested_count", &s.tested_count),
            ("reset_count", &s.reset_count),
            ("success_count", &s.success_count),
            ("failed_count", &s.failed_count),
        ],
    )
}

pub fn group_reset_users_error(error_text: &str) -> String {
    tr(
        "admin_wallets.group_reset_users_failed",
        &[("error", &error_text)],
    )
}
