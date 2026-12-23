use serde::Serialize;

use super::common::WebAppAuthRequest;
use crate::validate::Validate;

#[derive(Debug, Clone, Serialize)]
pub struct WebAppTrialOffer {
    pub panel_code: i64,
    pub name: String,
    pub gb: f64,
    pub days: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppTrialOptionsResponse {
    pub ok: bool,
    pub error: Option<String>,
    #[model(default = "unavailable")]
    pub reason: String,
    pub offers: Vec<WebAppTrialOffer>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebAppTrialService {
    pub code: String,
    pub username: String,
    pub panel_name: String,
    pub status: String,
    pub used_traffic_bytes: i64,
    pub total_traffic_bytes: i64,
    pub expiration_timestamp: Option<i64>,
    pub subscription_url: String,
    pub single_config_links: Vec<String>,
    pub is_test: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct WebAppTrialClaimRequest {
    #[field(flatten)]
    pub auth: WebAppAuthRequest,
    pub panel_code: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppTrialClaimResponse {
    pub ok: bool,
    pub error: Option<String>,
    pub service_code: Option<i64>,
    pub service: Option<WebAppTrialService>,
}
