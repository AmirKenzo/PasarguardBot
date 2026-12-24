use crate::keyboards::markup::{InlineButton, InlineRows};
use pgb_core::i18n::tr;

pub const BACK_TO_DISCOUNT_MENU: &str = "discount_back_menu";
pub const BACK_TO_DISCOUNT_LIST: &str = "BackToTakhfifList";
pub const DISCOUNT_LIST: &str = "discount_list";
pub const DISCOUNT_CREATE: &str = "discount_create";
pub const DISCOUNT_STATS: &str = "discount_stats";
pub const BACK_TO_ADMIN_PANEL: &str = "discount_back_admin";

pub const CREATE_BACK_FROM_DAYS: &str = "discount_create_back_from_days";
pub const CREATE_BACK_DAYS: &str = "discount_create_back_days";
pub const CREATE_BACK_LIMIT: &str = "discount_create_back_limit";
pub const CREATE_BACK_USER_LIMIT: &str = "discount_create_back_user_limit";
pub const CREATE_BACK_FROM_PERCENT: &str = "discount_create_back_from_percent";
pub const CREATE_BACK_PERCENT: &str = "discount_create_back_percent";

fn b(text: impl Into<String>, data: impl Into<Vec<u8>>) -> InlineButton {
    InlineButton::inline(text, data)
}

pub fn back_row(data: impl Into<Vec<u8>>) -> Vec<InlineButton> {
    vec![b(tr("common.back", &[]), data)]
}

fn row(items: &[(&str, &str)]) -> Vec<InlineButton> {
    items.iter().map(|(text, data)| b(*text, *data)).collect()
}

fn hours(hours: i64) -> InlineButton {
    b(
        tr("format.hours", &[("count", &hours)]),
        format!("discount_hours_{hours}"),
    )
}

fn days(days: i64) -> InlineButton {
    b(
        tr("format.days", &[("count", &days)]),
        format!("discount_days_{days}"),
    )
}

fn custom_row(data: &str) -> Vec<InlineButton> {
    vec![b(tr("admin_discounts.custom_button", &[]), data)]
}

pub fn main_menu_buttons() -> InlineRows {
    vec![
        vec![b(tr("admin_discounts.stats_button", &[]), DISCOUNT_STATS)],
        vec![
            b(tr("admin_discounts.list_button", &[]), DISCOUNT_LIST),
            b(tr("admin_discounts.create_button", &[]), DISCOUNT_CREATE),
        ],
        vec![b(tr("common.back_to_panel", &[]), BACK_TO_ADMIN_PANEL)],
    ]
}

pub fn stats_buttons() -> InlineRows {
    vec![
        vec![b(tr("admin_discounts.refresh_stats_button", &[]), DISCOUNT_STATS)],
        vec![b(tr("common.back", &[]), BACK_TO_DISCOUNT_MENU)],
    ]
}

pub fn create_type_buttons() -> InlineRows {
    vec![
        vec![b(tr("admin_discounts.public", &[]), "discount_type_public")],
        vec![b(tr("admin_discounts.private", &[]), "discount_type_private")],
        vec![b(
            tr("admin_discounts.custom_code_button", &[]),
            "discount_custom_start",
        )],
        back_row(BACK_TO_DISCOUNT_MENU),
    ]
}

pub fn days_buttons() -> InlineRows {
    vec![
        vec![hours(1), hours(3), hours(6)],
        vec![hours(12), hours(24)],
        vec![days(1), days(2), days(3)],
        vec![days(4), days(5), days(6), days(7)],
        vec![days(30), days(60), days(90)],
        vec![days(180), days(365)],
        custom_row("discount_days_custom"),
        back_row(CREATE_BACK_FROM_DAYS),
    ]
}

pub fn limit_buttons() -> InlineRows {
    vec![
        row(&[
            ("1", "discount_limit_1"),
            ("2", "discount_limit_2"),
            ("3", "discount_limit_3"),
            ("5", "discount_limit_5"),
        ]),
        row(&[
            ("10", "discount_limit_10"),
            ("15", "discount_limit_15"),
            ("25", "discount_limit_25"),
        ]),
        row(&[
            ("50", "discount_limit_50"),
            ("100", "discount_limit_100"),
            ("200", "discount_limit_200"),
        ]),
        row(&[("500", "discount_limit_500"), ("1000", "discount_limit_1000")]),
        custom_row("discount_limit_custom"),
        back_row(CREATE_BACK_DAYS),
    ]
}

pub fn percent_buttons() -> InlineRows {
    vec![
        row(&[
            ("5%", "discount_percent_5"),
            ("10%", "discount_percent_10"),
            ("15%", "discount_percent_15"),
        ]),
        row(&[
            ("20%", "discount_percent_20"),
            ("25%", "discount_percent_25"),
            ("30%", "discount_percent_30"),
        ]),
        row(&[
            ("40%", "discount_percent_40"),
            ("50%", "discount_percent_50"),
            ("75%", "discount_percent_75"),
        ]),
        row(&[("100%", "discount_percent_100")]),
        custom_row("discount_percent_custom"),
        back_row(CREATE_BACK_FROM_PERCENT),
    ]
}

pub fn edit_percent_buttons() -> InlineRows {
    vec![
        row(&[
            ("10%", "edit_discount_percent_10"),
            ("20%", "edit_discount_percent_20"),
            ("30%", "edit_discount_percent_30"),
        ]),
        row(&[
            ("40%", "edit_discount_percent_40"),
            ("50%", "edit_discount_percent_50"),
        ]),
        custom_row("edit_discount_percent_custom"),
        back_row("discount_info_back"),
    ]
}

pub fn edit_limit_buttons() -> InlineRows {
    vec![
        row(&[
            ("1", "edit_discount_limit_1"),
            ("5", "edit_discount_limit_5"),
            ("10", "edit_discount_limit_10"),
        ]),
        row(&[
            ("25", "edit_discount_limit_25"),
            ("50", "edit_discount_limit_50"),
            ("100", "edit_discount_limit_100"),
        ]),
        custom_row("edit_discount_limit_custom"),
        back_row("discount_info_back"),
    ]
}

fn user_limit_rows(prefix: &str, back: &str) -> InlineRows {
    vec![
        [1, 2, 3, 5]
            .iter()
            .map(|limit| b(limit.to_string(), format!("{prefix}{limit}")))
            .collect(),
        vec![b(
            tr("admin_discounts.no_user_limit_button", &[]),
            format!("{prefix}0"),
        )],
        custom_row(&format!("{prefix}custom")),
        back_row(back),
    ]
}

pub fn user_limit_buttons() -> InlineRows {
    user_limit_rows("discount_userlimit_", CREATE_BACK_LIMIT)
}

pub fn edit_user_limit_buttons() -> InlineRows {
    user_limit_rows("edit_discount_userlimit_", "discount_info_back")
}

pub fn extend_buttons(code: &str) -> InlineRows {
    let hours = |hours: i64| {
        b(
            tr("format.hours", &[("count", &hours)]),
            format!("ExtendDiscSec:{code}:{}", hours * 3600),
        )
    };
    let days = |days: i64| {
        b(
            tr("format.days", &[("count", &days)]),
            format!("ExtendDiscSec:{code}:{}", days * 86400),
        )
    };
    vec![
        vec![hours(1), hours(6), hours(24)],
        vec![days(1), days(7), days(30)],
        vec![b(
            tr("admin_discounts.extend_custom_button", &[]),
            format!("ExtendDiscountCustom:{code}"),
        )],
        back_row("discount_info_back"),
    ]
}

pub fn discount_info_buttons(code: &str) -> InlineRows {
    vec![
        vec![
            b(
                tr("admin_discounts.edit_code_button", &[]),
                format!("EditDiscCode:{code}"),
            ),
            b(
                tr("admin_discounts.edit_percent_button", &[]),
                format!("EditDiscPercent:{code}"),
            ),
        ],
        vec![
            b(
                tr("admin_discounts.edit_limit_button", &[]),
                format!("EditDiscLimit:{code}"),
            ),
            b(
                tr("admin_discounts.reset_usage_button", &[]),
                format!("ResetDiscUsage:{code}"),
            ),
        ],
        vec![
            b(tr("admin_discounts.public", &[]), format!("SetDiscPublic:{code}")),
            b(
                tr("admin_discounts.private", &[]),
                format!("SetDiscPrivate:{code}"),
            ),
        ],
        vec![
            b(
                tr("admin_discounts.edit_user_limit_button", &[]),
                format!("EditDiscUserLimit:{code}"),
            ),
            b(
                tr("admin_discounts.edit_user_button", &[]),
                format!("EditDiscUser:{code}"),
            ),
        ],
        vec![b(
            tr("admin_discounts.extend_button", &[]),
            format!("ExtendDiscountMenu:{code}"),
        )],
        vec![b(
            tr("admin_discounts.delete_button", &[]),
            format!("DeleteDiscount:{code}"),
        )],
        vec![b(tr("common.back_to_list", &[]), BACK_TO_DISCOUNT_LIST)],
    ]
}
