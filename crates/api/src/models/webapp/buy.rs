use serde::Serialize;

use super::common::WebAppAuthRequest;
use crate::validate::Validate;

#[derive(Debug, Clone, Serialize)]
pub struct WebAppBuyPanelItem {
    pub code: i64,
    pub name: String,
    pub display_mode: String,
    pub durations: Vec<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct WebAppBuyOptionsRequest {
    #[field(flatten)]
    pub auth: WebAppAuthRequest,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppBuyOptionsResponse {
    pub ok: bool,
    pub single_panel_buy_mode: bool,
    pub panels: Vec<WebAppBuyPanelItem>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebAppBuyPlanItem {
    pub id: i64,
    pub storage: f64,
    pub duration: i64,
    pub price: i64,
    pub plan_type: String,
    pub data_limit_reset_strategy: String,
    pub ip_limit: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct WebAppBuyPlansRequest {
    #[field(flatten)]
    pub auth: WebAppAuthRequest,
    pub panel_code: i64,
    pub duration: Option<i64>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppBuyPlansResponse {
    pub ok: bool,
    pub panel: Option<WebAppBuyPanelItem>,
    pub durations: Vec<i64>,
    pub plans: Vec<WebAppBuyPlanItem>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct WebAppBuyUsernameRequest {
    #[field(flatten)]
    pub auth: WebAppAuthRequest,
    pub panel_code: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppBuyUsernameResponse {
    pub ok: bool,
    pub username: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct WebAppBuyPreviewRequest {
    #[field(flatten)]
    pub auth: WebAppAuthRequest,
    pub panel_code: i64,
    pub plan_id: i64,
    pub username: String,
    pub discount_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppBuyPreviewResponse {
    pub ok: bool,
    pub panel_name: Option<String>,
    pub plan: Option<WebAppBuyPlanItem>,
    pub username: Option<String>,
    pub base_price: Option<i64>,
    pub final_price: Option<i64>,
    pub discount_percent: i64,
    pub balance: Option<i64>,
    pub balance_after: Option<i64>,
    pub can_pay: bool,
    pub locations: Vec<String>,
    pub error: Option<String>,
}

pub type WebAppBuyConfirmRequest = WebAppBuyPreviewRequest;

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppBuyConfirmResponse {
    pub ok: bool,
    pub message: Option<String>,
    pub service_code: Option<i64>,
    pub username: Option<String>,
    pub panel_name: Option<String>,
    pub volume_bytes: Option<i64>,
    pub duration: Option<i64>,
    pub ip_limit: Option<i64>,
    pub subscription_url: Option<String>,
    pub subscription_links_text: Option<String>,
    pub single_config_links_text: Option<String>,
    pub amount_paid: Option<i64>,
    pub new_balance: Option<i64>,
    pub creation_time_ms: Option<i64>,
    pub error: Option<String>,
}
