use serde::Serialize;

use super::common::PanelRequest;
use super::resellers::PanelPanelOption;
use crate::validate::Validate;

#[derive(Debug, Clone, Serialize)]
pub struct BotServiceRow {
    pub id: i64,
    pub panel_code: i64,
    pub panel_name: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub group_ids: Vec<i64>,
    pub price_per_gb: i64,
    pub sale_enabled: bool,
    pub max_users: i64,
    pub max_user_gb: f64,
    pub max_user_days: i64,
    pub resellers: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BotServicesResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub services: Vec<BotServiceRow>,
    pub panels: Vec<PanelPanelOption>,
}

#[derive(Debug, Clone, Validate)]
pub struct BotServiceGroupsRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub panel_code: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BotServiceGroup {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BotServiceGroupsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub groups: Vec<BotServiceGroup>,
}

#[derive(Debug, Clone, Validate)]
pub struct BotServiceSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub id: Option<i64>,
    pub panel_code: i64,
    #[field(min_length = 1, max_length = 64)]
    pub name: String,
    #[field(max_length = 500)]
    pub description: Option<String>,
    #[field(default)]
    pub group_ids: Vec<i64>,
    #[field(ge = 0)]
    pub price_per_gb: i64,
    #[field(default = true)]
    pub sale_enabled: bool,
    #[field(default = 0, ge = 0)]
    pub max_users: i64,
    #[field(default = 0.0, ge = 0)]
    pub max_user_gb: f64,
    #[field(default = 0, ge = 0)]
    pub max_user_days: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct BotServiceToggleRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub id: i64,
    pub sale_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Validate)]
pub struct BotSettings {
    #[field(default = true)]
    pub sale_mode: bool,
    #[field(default = 0)]
    pub min_start_balance: i64,
}

impl Default for BotSettings {
    fn default() -> Self {
        Self {
            sale_mode: true,
            min_start_balance: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BotSettingsUpdate {
    pub sale_mode: Option<bool>,
    #[field(ge = 0, le = 1_000_000_000)]
    pub min_start_balance: Option<i64>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BotSettingsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub settings: BotSettings,
    #[model(default = true)]
    pub global_sale_mode: bool,
    pub services_on_sale: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct BotSettingsSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub settings: BotSettingsUpdate,
}

#[derive(Debug, Clone, Default, Serialize, Validate)]
pub struct BotGrantTerms {
    #[field(ge = 0)]
    pub price_per_gb: Option<i64>,
    #[field(ge = 0)]
    pub max_users: Option<i64>,
    #[field(ge = 0)]
    pub max_user_gb: Option<f64>,
    #[field(ge = 0)]
    pub max_user_days: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BotGrantRow {
    pub id: i64,
    pub reseller_id: i64,
    pub telegram_id: i64,
    pub service_id: i64,
    pub service_name: String,
    pub status: String,
    pub price_per_gb: i64,
    pub max_users: i64,
    pub max_user_gb: f64,
    pub max_user_days: i64,
    pub own_terms: BotGrantTerms,
    pub users: i64,
    pub balance: i64,
    pub reject_reason: Option<String>,
    pub requested_at: i64,
    pub decided_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BotRequestsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub requests: Vec<BotGrantRow>,
}

#[derive(Debug, Clone, Validate)]
pub struct BotGrantIdRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub grant_id: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct BotGrantApproveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub grant_id: i64,
    #[field(default)]
    pub terms: BotGrantTerms,
}

#[derive(Debug, Clone, Validate)]
pub struct BotGrantRejectRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub grant_id: i64,
    #[field(max_length = 300)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct BotGrantManualRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub telegram_id: i64,
    pub service_id: i64,
    #[field(default)]
    pub terms: BotGrantTerms,
}

#[derive(Debug, Clone, Serialize)]
pub struct BotResellerRow {
    pub id: i64,
    pub telegram_id: i64,
    pub status: String,
    pub balance: i64,
    pub users: i64,
    pub usage_24h_bytes: i64,
    pub usage_24h_amount: i64,
    pub services: Vec<String>,
    pub username_prefix: String,
    pub username_suffix: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BotResellersResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub resellers: Vec<BotResellerRow>,
}

#[derive(Debug, Clone, Validate)]
pub struct BotResellerIdRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub id: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct BotResellerNamingRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub id: i64,
    #[field(default = "", max_length = 16)]
    pub username_prefix: String,
    #[field(default = "", max_length = 16)]
    pub username_suffix: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BotResellerUserRow {
    pub id: i64,
    pub name: String,
    pub username: String,
    pub service_name: String,
    pub disabled_by: Option<String>,
    pub billed_bytes: i64,
    pub cost: i64,
    pub note: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BotResellerDetailResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub reseller: Option<BotResellerRow>,
    pub grants: Vec<BotGrantRow>,
    pub users: Vec<BotResellerUserRow>,
}

#[derive(Debug, Clone, Validate)]
pub struct BotResellerUserIdRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub user_id: i64,
}
