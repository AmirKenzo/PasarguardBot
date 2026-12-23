use serde::Serialize;

use super::common::{PageMeta, PanelRequest};
use crate::validate::Validate;

#[derive(Debug, Clone, Serialize)]
pub struct PanelServiceRow {
    pub code: i64,
    pub user_id: Option<i64>,
    pub username: Option<String>,
    pub panel: Option<String>,
    pub panel_code: Option<i64>,
    pub package_size: Option<f64>,
    pub expiration_time: Option<i64>,
    pub enable: bool,
    pub expired: bool,
    pub is_test: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelServicesRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 25, ge = 1, le = 100)]
    pub limit: i64,
    #[field(default = "", max_length = 64)]
    pub q: String,
    #[field(default = "")]
    pub panel: String,
    #[field(default = "")]
    pub state: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelPanelOption {
    pub code: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelServicesResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub services: Vec<PanelServiceRow>,
    pub panels: Vec<PanelPanelOption>,
    pub meta: PageMeta,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelServiceToggleRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    pub enabled: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelServiceDeleteRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
}
