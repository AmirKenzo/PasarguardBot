use serde::Serialize;
use serde_json::{Map, Value};

use crate::models::panel::common::PanelRequest;
use crate::validate::Validate;

#[derive(Debug, Clone, Serialize)]
pub struct PanelSelectOption {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelSettingField {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub default: Value,
    pub value: Value,
    pub options: Option<Vec<PanelSelectOption>>,
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelSettingSection {
    pub key: String,
    pub fields: Vec<PanelSettingField>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelSettingsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub sections: Vec<PanelSettingSection>,
    #[model(default = true)]
    pub initialized: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelSettingsSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default)]
    pub values: Map<String, Value>,
}
