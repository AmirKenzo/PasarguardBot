use pgb_core::i18n::tr;
use pgb_domain::models::User;

use super::markup::{InlineButton, InlineRows};
use super::settings::sts_txt;

pub fn create_buttons_user_settings(user: &User) -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("user_settings.service_section", &[]),
            "no_action",
        )],
        vec![
            InlineButton::inline(
                tr(
                    "user_settings.show_service_word",
                    &[("state", &sts_txt(user.show_service_word))],
                ),
                "user_setting.show_service_word",
            ),
            InlineButton::inline(
                tr(
                    "user_settings.show_config_name",
                    &[("state", &sts_txt(user.show_config_name))],
                ),
                "user_setting.show_config_name",
            ),
        ],
        vec![
            InlineButton::inline(
                tr(
                    "user_settings.show_volume",
                    &[("state", &sts_txt(user.show_volume))],
                ),
                "user_setting.show_volume",
            ),
            InlineButton::inline(
                tr(
                    "user_settings.show_panel",
                    &[("state", &sts_txt(user.show_panel))],
                ),
                "user_setting.show_panel",
            ),
        ],
        vec![InlineButton::inline(
            tr(
                "user_settings.row_size",
                &[("count", &user.service_buttons_per_row)],
            ),
            "user_setting.row_size_menu",
        )],
        vec![InlineButton::inline(
            tr("user_settings.row_count", &[("count", &user.service_button_rows)]),
            "user_setting.row_count_menu",
        )],
        vec![InlineButton::inline(
            tr("user_settings.tools_section", &[]),
            "no_action",
        )],
        vec![InlineButton::inline(
            tr("user_settings.qr_button", &[]),
            "user_setting.qr_text",
        )],
        vec![InlineButton::inline(
            tr("user_settings.back", &[]),
            "user_setting.back",
        )],
    ]
}

fn numbered_button(i: i64, current: i64, prefix: &str) -> InlineButton {
    let text = if i == current {
        format!("✅ {i}")
    } else {
        i.to_string()
    };
    InlineButton::inline(text, format!("{prefix}{i}"))
}

pub fn create_buttons_row_size(current: i64) -> InlineRows {
    let mut first = Vec::new();
    let mut second = Vec::new();
    for i in 1..=8 {
        let button = numbered_button(i, current, "user_setting.row_size.");
        if i <= 4 {
            first.push(button);
        } else {
            second.push(button);
        }
    }
    vec![
        first,
        second,
        vec![InlineButton::inline(
            tr("user_settings.back", &[]),
            "user_setting.row_size.back",
        )],
    ]
}

pub fn create_buttons_row_count(current: i64) -> InlineRows {
    let buttons: Vec<InlineButton> = (1..=20)
        .map(|i| numbered_button(i, current, "user_setting.row_count."))
        .collect();
    let mut rows: InlineRows = buttons.chunks(5).map(<[InlineButton]>::to_vec).collect();
    rows.push(vec![InlineButton::inline(
        tr("user_settings.back", &[]),
        "user_setting.row_count.back",
    )]);
    rows
}
