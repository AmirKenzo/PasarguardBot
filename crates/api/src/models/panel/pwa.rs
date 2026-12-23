use serde::Serialize;

use super::common::PanelRequest;
use crate::extract::UploadFile;
use crate::validate::Validate;

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PwaSettingsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub app_name: String,
    pub short_name: String,
    pub description: String,
    pub has_custom_icon: bool,
    pub icon_version: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PwaSettingsSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = "", max_length = 45)]
    pub app_name: String,
    #[field(default = "", max_length = 12)]
    pub short_name: String,
    #[field(default = "", max_length = 300)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PwaIconUploadResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub icon_version: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PwaIconUploadForm {
    pub file: UploadFile,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}
