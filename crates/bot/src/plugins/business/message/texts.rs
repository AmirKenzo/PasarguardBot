use pgb_core::i18n::tr;
use pgb_domain::pyfmt::fmt_int_commas;

pub const ADMIN_HELP_TEXT: &str = "business.help";

pub const ADD_FORMAT_ERROR: &str = "business.add_format";
pub const ADD_NUMERIC_ERROR: &str = "business.add_number";
pub const REMOVE_FORMAT_ERROR: &str = "business.remove_format";
pub const REMOVE_NUMERIC_ERROR: &str = "business.remove_number";
pub const INFO_ID_ERROR: &str = "business.info_id";
pub const IP_EMPTY_ERROR: &str = "business.ip_missing";
pub const IP_INVALID_ERROR: &str = "business.ip_invalid";
pub const IP_NOT_FOUND: &str = "business.ip_not_found";

pub fn user_not_found_error(user_id: impl std::fmt::Display + Sync) -> String {
    tr("business.user_not_found", &[("id", &user_id)])
}

pub fn user_id_text(user_id: i64) -> String {
    format!("**UserID:** `{user_id}`")
}

pub fn balance_added_text(user_id: i64, old_balance: i64, amount: i64, new_balance: i64) -> String {
    tr(
        "business.balance_added",
        &[
            ("id", &user_id),
            ("before", &fmt_int_commas(old_balance)),
            ("amount", &fmt_int_commas(amount)),
            ("after", &fmt_int_commas(new_balance)),
        ],
    )
}

pub fn balance_removed_text(user_id: i64, old_balance: i64, amount: i64, new_balance: i64) -> String {
    tr(
        "business.balance_removed",
        &[
            ("id", &user_id),
            ("before", &fmt_int_commas(old_balance)),
            ("amount", &fmt_int_commas(amount)),
            ("after", &fmt_int_commas(new_balance)),
        ],
    )
}

pub fn insufficient_balance_text(old_balance: i64, amount: i64) -> String {
    tr(
        "business.balance_short",
        &[
            ("balance", &fmt_int_commas(old_balance)),
            ("amount", &fmt_int_commas(amount)),
        ],
    )
}

pub fn generic_error_text(error: &str) -> String {
    tr("business.error", &[("error", &error)])
}
