use serde::Serialize;
use serde_json::{Map, Value};

use super::common::PanelRequest;
use crate::validate::Validate;

pub const BANNER_POSITIONS: [&str; 3] = ["", "top", "bottom"];

#[derive(Debug, Clone, Serialize)]
pub struct PanelTextEntry {
    pub key: String,
    pub title: Option<String>,
    pub placeholders: Map<String, Value>,
    pub value: Option<String>,
    pub default_value: Option<String>,
    pub lang: Option<String>,
    pub banner_url: Option<String>,
    pub banner_position: Option<String>,
    pub stored: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelTextSection {
    pub key: String,
    pub name: Option<String>,
    pub icon: Option<String>,
    pub entries: Vec<PanelTextEntry>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelTextsRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = "", max_length = 64)]
    pub q: String,
    #[field(default = "", max_length = 10)]
    pub lang: String,
}

fn banner_positions() -> Vec<String> {
    BANNER_POSITIONS.iter().map(|p| p.to_string()).collect()
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelTextsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub sections: Vec<PanelTextSection>,
    #[model(default = banner_positions())]
    pub banner_positions: Vec<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelTextSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(min_length = 1, max_length = 100)]
    pub key: String,
    #[field(default = "", max_length = 8192)]
    pub value: String,
    #[field(default = "", max_length = 10)]
    pub lang: String,
    #[field(default = "", max_length = 500)]
    pub banner_url: String,
    #[field(default = "", max_length = 10)]
    pub banner_position: String,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelTextDeleteRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(min_length = 1, max_length = 100)]
    pub key: String,
    #[field(default = "", max_length = 10)]
    pub lang: String,
}
