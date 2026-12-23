use serde::Serialize;
use serde_json::{Map, Value};

use super::common::{PageMeta, PanelRequest};
use crate::validate::Validate;

pub const PANEL_OPTION_FIELDS: [&str; 4] = ["code", "name", "enable", "base_url"];
pub const DEFAULT_PANEL_OPTION_FIELDS: [&str; 2] = ["code", "name"];

fn default_fields() -> Vec<String> {
    DEFAULT_PANEL_OPTION_FIELDS
        .iter()
        .map(|field| field.to_string())
        .collect()
}

#[derive(Debug, Clone, Validate)]
pub struct PanelOptionsRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 25, ge = 1, le = 100)]
    pub limit: i64,
    #[field(default = "", max_length = 64)]
    pub q: String,
    #[field(default = default_fields())]
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelOptionRow {
    pub code: i64,
    pub name: Option<String>,
    pub enable: Option<bool>,
    pub base_url: Option<String>,
}

impl PanelOptionRow {
    pub fn from_values(values: &Map<String, Value>) -> Option<Self> {
        let code = values.get("code")?.as_i64()?;
        Some(Self {
            code,
            name: values.get("name").and_then(Value::as_str).map(str::to_string),
            enable: values.get("enable").and_then(Value::as_bool),
            base_url: values.get("base_url").and_then(Value::as_str).map(str::to_string),
        })
    }
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelOptionsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub panels: Vec<PanelOptionRow>,
    pub meta: PageMeta,
}
