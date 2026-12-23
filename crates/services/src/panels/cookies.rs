use pgb_core::i18n::I18n;

pub fn cookie_remaining_seconds(cookie: Option<&str>) -> Option<i64> {
    pgb_panel::jwt::remaining_seconds(cookie)
}

pub fn format_cookie_validity(cookie: Option<&str>, lang: &str) -> String {
    let i18n = I18n::global();
    let Some(remaining) = cookie_remaining_seconds(cookie) else {
        return i18n.t("panel_cookies.invalid", Some(lang), &[]);
    };
    if remaining <= 0 {
        return i18n.t("panel_cookies.expired", Some(lang), &[]);
    }
    i18n.t(
        "panel_cookies.valid_for",
        Some(lang),
        &[
            ("days", &(remaining / 86_400)),
            ("hours", &(remaining % 86_400 / 3_600)),
            ("minutes", &(remaining % 3_600 / 60)),
        ],
    )
}
