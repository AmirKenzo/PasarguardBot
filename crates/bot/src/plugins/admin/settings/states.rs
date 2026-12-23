use serde_json::Value;

use crate::shared::utils::pytext::py_int_text;

pub const SETTINGS_ADMIN_STEPS: [&str; 1] = ["keyboard_btn_set_icon"];

pub const SETTINGS_CALLBACK_PREFIXES: [&str; 15] = [
    "edit_keyboard:",
    "keyboard_btn_edit_text:",
    "keyboard_btn_color:",
    "keyboard_btn_icon:",
    "keyboard_btn_icon_clear:",
    "keyboard_page:",
    "text_sections_page:",
    "text_section:",
    "text_keys_page:",
    "edit_text:",
    "reset_text:",
    "confirm_save_text:",
    "cancel_save_text:",
    "edit_banner_url:",
    "set_banner_position:",
];

pub const SETTINGS_MENU_PATTERN: &str = r"^settings_menu(?::[a-z_]+)?$";
pub const SETTINGS_TOGGLE_PREFIX: &str = "settings.";
pub const PANEL_STEP: &str = "panel";

pub fn as_int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|float| float.trunc() as i64)),
        Value::Bool(flag) => Some(i64::from(*flag)),
        Value::String(text) => py_int_text(text),
        _ => None,
    }
}

pub fn parse_stored_page(value: &Value) -> i64 {
    as_int(value).filter(|page| *page >= 1).unwrap_or(1)
}
