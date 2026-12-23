use pgb_core::i18n::tr;
pub const API_KEY_LOGIN_MODE_FLOW: [(&str, &str); 3] = [
    ("none", "phone_verified"),
    ("phone_verified", "all"),
    ("all", "none"),
];

pub fn keyboard_page_title(page: i64) -> String {
    match page {
        1..=6 => tr(&format!("admin_settings.keyboard_page_{page}"), &[]),
        _ => String::new(),
    }
}

pub fn flow_next(flow: &[(&str, &'static str)], current: &str, default: &'static str) -> &'static str {
    flow.iter()
        .find(|(from, _)| *from == current)
        .map_or(default, |(_, to)| *to)
}
