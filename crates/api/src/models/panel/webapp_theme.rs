use serde::Serialize;
use serde_json::{Map, Value};

use super::common::PanelRequest;
use crate::validate::Validate;

pub use pgb_services::theme::webapp::ThemeEntry as WebappThemeEntry;

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebappThemeOverviewResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    #[model(default = "telegram")]
    pub mode: String,
    #[model(default = "default")]
    pub active: String,
    #[model(default = true)]
    pub user_scheme: bool,
    pub user_pick: bool,
    pub themes: Vec<WebappThemeEntry>,
    pub max_themes: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct WebappThemeIdRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub theme_id: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct WebappThemeSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub theme_id: Option<i64>,
    #[field(default = "", max_length = 100)]
    pub name: String,
    pub theme: Map<String, Value>,
    #[field(default = "", max_length = 40)]
    pub source_bot: String,
    #[field(default = false)]
    pub imported: bool,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebappThemeSaveResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub theme_id: Option<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct WebappThemeActivateRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(max_length = 60)]
    pub active: String,
    pub theme: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Validate)]
pub struct WebappThemeOptionsRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub mode: Option<String>,
    pub user_scheme: Option<bool>,
    pub user_pick: Option<bool>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebappThemeShareResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub data: Map<String, Value>,
    pub file_name: String,
}
