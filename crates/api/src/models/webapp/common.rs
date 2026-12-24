use indexmap::IndexMap;
use serde::Serialize;

use crate::validate::Validate;

#[derive(Debug, Clone, Default, Serialize, Validate)]
pub struct WebAppUserData {
    pub id: i64,
    pub username: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub photo_url: Option<String>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct WebAppAuthRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct ServiceStatus {
    pub code: String,
    pub username: String,
    pub panel_name: Option<String>,
    pub status: Option<String>,
    pub used_traffic_bytes: i64,
    pub remaining_traffic_bytes: i64,
    pub total_traffic_bytes: i64,
    pub expiration_timestamp: Option<i64>,
    pub subscription_url: Option<String>,
    pub ip_limit: Option<i64>,
    pub helper_subscription_url: Option<String>,
    pub config_value: Option<i64>,
    pub lifetime_used_traffic: Option<i64>,
    pub last_connection: Option<i64>,
    pub last_edit: Option<i64>,
    pub period_start_timestamp: Option<i64>,
    pub reset_strategy: Option<String>,
    pub total_possible_traffic: Option<i64>,
    pub single_config_links: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ServiceButtons {
    pub copy_link: bool,
    pub change_link: bool,
    pub change_sub: bool,
    pub tamdid: bool,
    pub extend_time: bool,
    pub extra_volume: bool,
    pub qr: bool,
    pub other_links: bool,
    pub transfer_config: bool,
    pub client_list: bool,
    pub usage_chart: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct TransactionStats {
    pub count: i64,
    pub total_amount: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TransactionStatsSummary {
    pub manual: TransactionStats,
    pub crypto: TransactionStats,
    pub stars: TransactionStats,
    pub tonpays: TransactionStats,
    pub ir_gateways: IndexMap<String, TransactionStats>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiscountInfo {
    pub code: String,
    pub percent: i64,
    pub times_used: i64,
    pub usage_limit: i64,
    pub is_public: bool,
    pub expiration_timestamp: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct UserProfile {
    pub id: i64,
    pub username: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub photo_url: Option<String>,
    pub invite: i64,
    pub amount: i64,
    pub safe: bool,
    pub number: Option<String>,
    pub join_date: Option<i64>,
    pub discount: Option<DiscountInfo>,
    pub transactions: TransactionStatsSummary,
    pub has_api_key: bool,
    pub api_key_created_at: Option<i64>,
}
