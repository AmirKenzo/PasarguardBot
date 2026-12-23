use crate::shared::reseller_plan_guides::{CREATABLE_MODES, mode_icon, mode_name};

pub const STEP_ADD_FIELD: &str = "reseller_plan_add_field";
pub const STEP_EDIT_FIELD: &str = "reseller_plan_edit_field";
pub const STEP_EDIT_BTN_TEXT: &str = "reseller_plan_edit_btn_text";
pub const STEP_EDIT_BTN_ICON: &str = "reseller_plan_edit_btn_icon";
pub const STEP_IMPORT_USERNAME: &str = "reseller_import_username";
pub const STEP_IMPORT_TELEGRAM_ID: &str = "reseller_import_telegram_id";

pub const ADMIN_INPUT_STEPS: [&str; 6] = [
    STEP_ADD_FIELD,
    STEP_EDIT_FIELD,
    STEP_EDIT_BTN_TEXT,
    STEP_EDIT_BTN_ICON,
    STEP_IMPORT_USERNAME,
    STEP_IMPORT_TELEGRAM_ID,
];

pub const PANEL_KEY: &str = "reseller_plan_panel";
pub const ROLE_ID_KEY: &str = "reseller_plan_role_id";
pub const ROLE_NAME_KEY: &str = "reseller_plan_role_name";
pub const MODE_KEY: &str = "reseller_plan_mode";
pub const FIELD_KEY: &str = "reseller_plan_field";
pub const VALUE_KEY_PREFIX: &str = "reseller_plan_v_";
pub const EDIT_PLAN_KEY: &str = "reseller_edit_plan_id";
pub const EDIT_FIELD_KEY: &str = "reseller_edit_field";

pub fn pricing_mode_labels() -> Vec<(&'static str, String)> {
    CREATABLE_MODES
        .iter()
        .map(|mode| {
            let label = format!("{} {}", mode_icon(mode).unwrap_or(""), mode_name(Some(mode)));
            (*mode, label.trim().to_string())
        })
        .collect()
}
