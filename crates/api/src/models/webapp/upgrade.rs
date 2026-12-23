use serde::Serialize;

use crate::validate::Validate;

#[derive(Debug, Clone, Serialize)]
pub struct TimePlanItem {
    pub id: i64,
    pub duration_days: i64,
    pub price: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct VolumePlanItem {
    pub id: i64,
    pub storage_gb: f64,
    pub price: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct WebAppUpgradeOptionsRequest {
    pub code: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

pub type WebAppExtendTimeOptionsRequest = WebAppUpgradeOptionsRequest;
pub type WebAppExtraVolumeOptionsRequest = WebAppUpgradeOptionsRequest;

#[derive(Debug, Clone, Validate)]
pub struct WebAppUpgradeConfirmRequest {
    pub code: i64,
    pub plan_id: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

pub type WebAppExtendTimeConfirmRequest = WebAppUpgradeConfirmRequest;
pub type WebAppExtraVolumeConfirmRequest = WebAppUpgradeConfirmRequest;

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppExtendTimeOptionsResponse {
    pub ok: bool,
    pub service_code: Option<String>,
    pub panel_name: Option<String>,
    pub plans: Vec<TimePlanItem>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppExtendTimeConfirmResponse {
    pub ok: bool,
    pub new_balance: Option<i64>,
    pub new_expiration_timestamp: Option<i64>,
    pub added_days: Option<i64>,
    pub amount_paid: Option<i64>,
    pub config_name: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppExtraVolumeOptionsResponse {
    pub ok: bool,
    pub service_code: Option<String>,
    pub panel_name: Option<String>,
    pub plans: Vec<VolumePlanItem>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppExtraVolumeConfirmResponse {
    pub ok: bool,
    pub new_balance: Option<i64>,
    pub new_total_traffic_bytes: Option<i64>,
    pub added_bytes: Option<i64>,
    pub amount_paid: Option<i64>,
    pub config_name: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct WebAppTransferConfigRequest {
    pub code: i64,
    pub target_user_id: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppTransferConfigResponse {
    pub ok: bool,
    pub target_user_id: Option<i64>,
    pub error: Option<String>,
}
