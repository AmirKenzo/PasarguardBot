use indexmap::IndexMap;
use serde::Serialize;

use super::common::PanelRequest;
use crate::validate::Validate;

pub const HELP_STYLE_OPTIONS: [&str; 4] = ["none", "primary", "success", "danger"];

#[derive(Debug, Clone, Serialize, Validate)]
pub struct PanelHelpTarget {
    #[field(default = "", max_length = 40)]
    pub id: String,
    #[field(default = "", max_length = 64)]
    pub button_text: String,
    #[field(max_length = 20)]
    pub button_style: Option<String>,
    #[field(max_length = 64)]
    pub button_icon: Option<String>,
    #[field(default, max_length = 30)]
    pub patterns: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelHelpButton {
    pub id: i64,
    pub number: i64,
    pub kind: String,
    pub text: String,
    pub style: Option<String>,
    #[serde(serialize_with = "crate::json::ser::opt_int_as_string")]
    pub icon: Option<i64>,
    pub url: Option<String>,
    pub callback_key: Option<String>,
    pub repo: Option<String>,
    pub ios_url: Option<String>,
    pub targets: Vec<PanelHelpTarget>,
    pub legacy_categories: bool,
    pub custom_message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelHelpPreset {
    pub key: String,
    pub name: String,
    pub repo: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PanelHelpSync {
    pub running: bool,
    pub last_summary: Option<String>,
    pub log_channel_set: bool,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelHelpButtonsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub buttons: Vec<PanelHelpButton>,
    pub layout: Vec<Vec<i64>>,
    pub presets: Vec<PanelHelpPreset>,
    pub sync: PanelHelpSync,
    pub premium_emoji_enabled: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelHelpLayoutRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default, max_length = 200)]
    pub layout: Vec<Vec<i64>>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelHelpButtonSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub id: Option<i64>,
    #[field(choices("link", "app", "text"))]
    pub kind: String,
    #[field(min_length = 1, max_length = 64)]
    pub text: String,
    #[field(default = "none", max_length = 20)]
    pub style: String,
    #[field(default = "", max_length = 64)]
    pub icon: String,
    #[field(default = "", max_length = 500)]
    pub url: String,
    #[field(default = "", max_length = 241)]
    pub repo: String,
    #[field(default = "", max_length = 500)]
    pub ios_url: String,
    #[field(default, max_length = 20)]
    pub targets: Vec<PanelHelpTarget>,
    #[field(default = "", max_length = 4000)]
    pub custom_message: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelHelpButtonSaveResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub id: Option<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelHelpButtonIdRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub id: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelHelpPresetsRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default, max_length = 20)]
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelHelpReleaseRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(min_length = 3, max_length = 241)]
    pub repo: String,
    #[field(default, max_length = 20)]
    pub targets: Vec<PanelHelpTarget>,
    #[field(default = false)]
    pub refresh: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelHelpReleaseFile {
    pub name: String,
    pub size_mb: f64,
    pub target_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelHelpReleaseResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub tag: String,
    pub files: Vec<PanelHelpReleaseFile>,
    pub matches: IndexMap<String, i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelHelpVersion {
    pub tag: String,
    pub count: i64,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelHelpVersionsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub versions: Vec<PanelHelpVersion>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelHelpVersionDeleteRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub id: i64,
    #[field(default = "", max_length = 120)]
    pub tag: String,
}
