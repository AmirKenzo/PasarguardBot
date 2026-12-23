use crate::keyboards::registry::static_text;
use pgb_core::i18n::tr;
use pgb_domain::format::dates::{DateInput, time_date};
use pgb_domain::models::{DiscountCode, User};

use crate::plugins::user::reseller::helpers::fmt_commas;

pub fn discount_code_text(discount: &DiscountCode) -> String {
    let expiration = time_date(discount.expiration_date.map(|ts| DateInput::Timestamp(ts as f64))).ok();
    let (jf, remaining) = expiration
        .map(|date| (date.jf, date.remaining_days))
        .unwrap_or_default();
    let is_public = discount.is_public.unwrap_or(false);
    let usage_line = if is_public {
        String::new()
    } else {
        tr(
            "profile.discount_usage",
            &[
                ("used", &discount.times_used.unwrap_or(0)),
                ("limit", &discount.usage_limit.unwrap_or(0)),
            ],
        )
    };
    let kind = if is_public {
        static_text("profile.discount_public")
    } else {
        static_text("profile.discount_private")
    };
    tr(
        "profile.discount",
        &[
            ("code", &discount.code),
            ("percent", &discount.discount_percentage),
            ("usage", &usage_line),
            ("type", &kind),
            ("date", &jf),
            ("remaining", &remaining),
        ],
    )
}

pub fn profile_message(user_id: i64, info: &User, date_label: &str, discount_status: &str) -> String {
    let number = info
        .number
        .clone()
        .unwrap_or_else(|| tr("profile.phone_missing", &[]));
    tr(
        "profile.info",
        &[
            ("user_id", &user_id),
            ("invited", &fmt_commas(info.invite.unwrap_or(0))),
            ("balance", &fmt_commas(info.amount.unwrap_or(0))),
            ("number", &number),
            ("date", &date_label),
            ("discount", &discount_status),
        ],
    )
}
