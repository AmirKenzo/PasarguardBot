use serde::Serialize;

use super::common::{ServiceButtons, ServiceStatus};
use crate::validate::Validate;

#[derive(Debug, Clone, Validate)]
pub struct WebAppChangeLinkRequest {
    pub code: i64,
    pub init_data: Option<String>,
    pub session_token: Option<String>,
}

pub type WebAppChangeSubscriptionRequest = WebAppChangeLinkRequest;

#[derive(Debug, Clone, Validate)]
pub struct WebAppServicesRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 10, ge = 1, le = 30)]
    pub limit: i64,
    pub search: Option<String>,
    pub panel_code: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelGroupItem {
    pub panel_code: i64,
    pub panel_name: String,
    pub service_count: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppServicesResponse {
    pub ok: bool,
    pub services: Option<Vec<ServiceStatus>>,
    pub total: i64,
    #[model(default = 1)]
    pub page: i64,
    #[model(default = 10)]
    pub limit: i64,
    pub total_pages: i64,
    pub grouping_enabled: bool,
    pub panel_groups: Option<Vec<PanelGroupItem>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct WebAppServiceCodeRequest {
    pub code: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

pub type WebAppServiceDetailRequest = WebAppServiceCodeRequest;
pub type WebAppClientsRequest = WebAppServiceCodeRequest;

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppServiceDetailResponse {
    pub ok: bool,
    pub service: Option<ServiceStatus>,
    pub buttons: Option<ServiceButtons>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebAppConfigLinkItem {
    pub index: i64,
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Validate)]
pub struct WebAppConfigLinksRequest {
    pub code: i64,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 500, ge = 1, le = 500)]
    pub limit: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppConfigLinksResponse {
    pub ok: bool,
    pub links: Vec<WebAppConfigLinkItem>,
    pub total: i64,
    #[model(default = 1)]
    pub page: i64,
    pub total_pages: i64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct WebAppClientItem {
    pub created_at: i64,
    pub user_agent: Option<String>,
    pub app_name: Option<String>,
    pub version: Option<String>,
    pub platform: Option<String>,
    pub ip_address: Option<String>,
    pub hwid: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppClientsResponse {
    pub ok: bool,
    pub clients: Vec<WebAppClientItem>,
    pub error: Option<String>,
}
