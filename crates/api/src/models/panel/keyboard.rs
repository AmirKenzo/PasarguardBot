use serde::Serialize;

use super::common::PanelRequest;
use crate::validate::Validate;

#[derive(Debug, Clone, Serialize)]
pub struct PanelKeyboardButton {
    pub key: String,
    pub section: String,
    pub title: Option<String>,
    pub default_text: Option<String>,
    pub text: Option<String>,
    pub default_text_en: Option<String>,
    pub text_en: Option<String>,
    pub style: Option<String>,
    pub default_style: Option<String>,
    #[serde(serialize_with = "crate::json::ser::opt_int_as_string")]
    pub default_icon: Option<i64>,
    #[serde(serialize_with = "crate::json::ser::opt_int_as_string")]
    pub icon: Option<i64>,
    pub hidden: bool,
    pub in_home: bool,
    pub blocked: String,
}

fn style_options() -> Vec<String> {
    pgb_services::theme::catalog::STYLE_OPTIONS
        .iter()
        .map(|s| s.to_string())
        .collect()
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelKeyboardResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub layout: Vec<Vec<String>>,
    pub buttons: Vec<PanelKeyboardButton>,
    pub home_keys: Vec<String>,
    pub sections: Vec<String>,
    #[model(default = style_options())]
    pub style_options: Vec<String>,
    pub premium_emoji_enabled: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelKeyboardLayoutRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default)]
    pub layout: Vec<Vec<String>>,
    #[field(default)]
    pub hidden: Vec<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelKeyboardButtonSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(min_length = 1, max_length = 100)]
    pub key: String,
    #[field(default = "", max_length = 100)]
    pub text: String,
    #[field(max_length = 100)]
    pub text_en: Option<String>,
    #[field(default = "", max_length = 20)]
    pub style: String,
    #[field(default = "", max_length = 64)]
    pub icon: String,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelKeyboardIconClearRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(min_length = 1, max_length = 100)]
    pub key: String,
}
