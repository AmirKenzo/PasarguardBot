use serde::Serialize;

use crate::validate::Validate;

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BotResellerOk {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct BotResellerServiceItem {
    pub id: i64,
    pub name: String,
    pub price_per_gb: i64,
    pub max_users: i64,
    pub max_user_gb: f64,
    pub max_user_days: i64,
    pub users: i64,
    pub usage_24h_bytes: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BotResellerStateResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub is_reseller: bool,
    pub status: Option<String>,
    pub balance: i64,
    pub burn_per_hour: i64,
    pub runway_hours: Option<f64>,
    pub usage_24h_bytes: i64,
    pub usage_24h_amount: i64,
    pub services: Vec<BotResellerServiceItem>,
    pub pending: Vec<String>,
    pub username_prefix: String,
    pub username_suffix: String,
    pub min_start_balance: i64,
    pub start_short: i64,
    #[model(default = true)]
    pub renew_alerts: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct BotResellerUserItem {
    pub id: i64,
    pub name: String,
    pub username: String,
    pub service_id: i64,
    pub service_name: String,
    pub note: Option<String>,
    pub status: Option<String>,
    pub disabled_by: Option<String>,
    pub used_bytes: i64,
    pub limit_bytes: i64,
    pub expire: Option<i64>,
    pub online_at: Option<i64>,
    pub cost: i64,
    pub live: bool,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BotResellerUsersRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub service_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BotResellerUsersResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub users: Vec<BotResellerUserItem>,
    pub live_error: bool,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BotResellerUserRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub id: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BotResellerUserResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub user: Option<BotResellerUserItem>,
    pub subscription_url: Option<String>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BotResellerCreateRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub service_id: i64,
    #[field(max_length = 32)]
    pub name: String,
    #[field(default = 0.0, ge = 0)]
    pub gb: f64,
    #[field(default = 0, ge = 0)]
    pub days: i64,
    #[field(max_length = 200)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BotResellerEditRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub id: i64,
    #[field(default = 0.0, ge = 0)]
    pub gb: f64,
    #[field(default = 0, ge = 0)]
    pub days: i64,
    #[field(max_length = 200)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BotResellerExtendRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub id: i64,
    #[field(default = 0.0, ge = 0, le = 1_000_000)]
    pub gb: f64,
    #[field(default = 0, ge = 0, le = 3650)]
    pub days: i64,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BotResellerRenewAlertsRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BotResellerServiceRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub service_id: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct BotResellerOfferItem {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub price_per_gb: i64,
    pub max_users: i64,
    pub max_user_gb: f64,
    pub max_user_days: i64,
    pub status: Option<String>,
    pub reject_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BotResellerOffersResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub open: bool,
    pub min_start_balance: i64,
    pub offers: Vec<BotResellerOfferItem>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BotResellerToggleRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub id: i64,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct BotResellerUsageRow {
    pub hour: i64,
    pub service_id: i64,
    pub service_name: String,
    pub bytes: i64,
    pub amount: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BotResellerUsageResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub rows: Vec<BotResellerUsageRow>,
}
