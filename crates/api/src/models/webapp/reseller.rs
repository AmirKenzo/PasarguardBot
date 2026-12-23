use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::validate::Validate;

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct ResellerPlanFeatures {
    pub renewable: bool,
    pub expires: bool,
    pub unlimited_volume: bool,
    pub usage_cap: bool,
    pub needs_wallet: bool,
    pub extra_day_price: i64,
    pub extra_gb_price: i64,
    pub extra_user_price: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ResellerPlanItem {
    pub id: i64,
    pub pricing_mode: String,
    pub name: Option<String>,
    pub price: i64,
    pub unit_price: i64,
    pub min_volume: f64,
    pub max_volume: f64,
    pub volume_step: f64,
    pub data_limit_bytes: i64,
    pub max_users: i64,
    pub duration_days: i64,
    pub needs_volume: bool,
    pub needs_wallet: bool,
    pub features: ResellerPlanFeatures,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ResellerPanelItem {
    pub code: i64,
    pub name: String,
    pub plans: Vec<ResellerPlanItem>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerBuyOptionsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub enabled: bool,
    pub min_wallet_balance: i64,
    pub grace_days: i64,
    pub balance: i64,
    pub panels: Vec<ResellerPanelItem>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct WebAppResellerUsernameRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub panel_code: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerUsernameResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub username: Option<String>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct WebAppResellerBuyRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub panel_code: i64,
    pub plan_id: i64,
    #[field(max_length = 32)]
    pub username: String,
    #[field(gt = 0, le = 1_000_000)]
    pub volume: Option<f64>,
    #[field(max_length = 64)]
    pub discount_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerBuyPreviewResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub panel_name: Option<String>,
    pub plan: Option<ResellerPlanItem>,
    pub username: Option<String>,
    pub volume: Option<f64>,
    pub base_price: i64,
    pub final_price: i64,
    pub discount_percent: i64,
    pub balance: i64,
    pub balance_after: i64,
    pub can_pay: bool,
    pub wallet_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerBuyConfirmResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub account_code: Option<i64>,
    pub panel_url: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub amount_paid: i64,
    pub new_balance: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ResellerAccountItem {
    pub code: i64,
    pub username: String,
    pub panel_name: Option<String>,
    pub pricing_mode: String,
    pub status: String,
    pub expiration_timestamp: Option<i64>,
    pub max_users: i64,
    pub created_timestamp: Option<i64>,
    pub extra_users: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerAccountsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub accounts: Vec<ResellerAccountItem>,
    pub balance: i64,
    pub burn_per_hour: i64,
    pub runway_hours: Option<f64>,
    pub can_buy: bool,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct WebAppResellerCodeRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub code: i64,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct WebAppResellerDeleteRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub code: i64,
    #[field(default = "", max_length = 64)]
    pub confirm_username: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct ResellerRenewPlanItem {
    pub id: i64,
    pub name: Option<String>,
    pub price: i64,
    pub data_limit_bytes: i64,
    pub duration_days: i64,
    pub pricing_mode: Option<String>,
    pub max_users: i64,
    #[model(default = true)]
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ResellerEventItem {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub data: Map<String, Value>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerAccountResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub account: Option<ResellerAccountItem>,
    pub panel_url: Option<String>,
    pub actions: Vec<String>,
    pub admin_locked: bool,
    #[model(default = true)]
    pub live: bool,
    pub used_traffic_bytes: i64,
    pub data_limit_bytes: i64,
    pub total_users: i64,
    pub usage_cap_bytes: Option<i64>,
    pub purchased_volume: Option<f64>,
    pub rate: f64,
    pub balance: Option<i64>,
    pub billed_total: Option<i64>,
    pub runway_hours: Option<f64>,
    pub grace_days_left: Option<i64>,
    pub renew_plans: Vec<ResellerRenewPlanItem>,
    pub capacity_price_per_user: i64,
    pub capacity_presets: Vec<i64>,
    pub events: Vec<ResellerEventItem>,
    pub plan: Option<ResellerPlanItem>,
    pub features: Option<ResellerPlanFeatures>,
    pub plan_max_users: i64,
    pub extra_users: i64,
    pub grace_days: i64,
    pub min_wallet_balance: i64,
    pub addon_presets: IndexMap<String, Vec<i64>>,
    pub addon_max_quantity: IndexMap<String, i64>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerPasswordResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub password: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerActionResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub new_balance: Option<i64>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct WebAppResellerRenewRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub code: i64,
    pub plan_id: i64,
    #[field(max_length = 64)]
    pub discount_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerRenewPreviewResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub plan: Option<ResellerRenewPlanItem>,
    pub base_price: i64,
    pub final_price: i64,
    pub discount_percent: i64,
    pub balance: i64,
    pub can_pay: bool,
    pub balance_after: i64,
    pub expiry_before: Option<i64>,
    pub expiry_after: Option<i64>,
    pub data_limit_before: i64,
    pub data_limit_after: i64,
    pub max_users: i64,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct WebAppResellerUsageCapRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub code: i64,
    #[field(ge = 0, le = 1_000_000)]
    pub usage_cap_gb: Option<f64>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct WebAppResellerCapacityRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub code: i64,
    #[field(ge = 1, le = 10_000)]
    pub quantity: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerCapacityPreviewResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub price_per_user: i64,
    pub total_price: i64,
    pub limit_before: i64,
    pub limit_after: i64,
    pub balance: i64,
    pub can_pay: bool,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct WebAppResellerAddonRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub code: i64,
    #[field(choices("extra_days", "extra_volume", "buy_user_capacity"))]
    pub addon: String,
    #[field(ge = 1, le = 100_000)]
    pub quantity: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerAddonPreviewResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub addon: Option<String>,
    pub quantity: i64,
    pub unit_price: i64,
    pub total: i64,
    pub before: i64,
    pub after: i64,
    pub balance: i64,
    pub balance_after: i64,
    pub can_pay: bool,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct WebAppResellerPageRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub code: i64,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 20, ge = 1, le = 50)]
    pub limit: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct ResellerUsageRow {
    pub snapshot_at: i64,
    pub period_start: Option<i64>,
    #[model(default = "usage")]
    pub kind: String,
    pub used_bytes: i64,
    pub billed_minutes: Option<i64>,
    pub unit_price: Option<f64>,
    pub rate_estimated: bool,
    pub amount: i64,
    pub is_debt: bool,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerUsageResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub rows: Vec<ResellerUsageRow>,
    pub total_billed: i64,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppResellerEventsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub events: Vec<ResellerEventItem>,
    pub total: i64,
}
