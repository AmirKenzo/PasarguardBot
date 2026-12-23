use serde::Serialize;

use crate::models::panel::common::PanelRequest;
use crate::validate::Validate;

pub const WALLET_TYPES: [&str; 7] = [
    "TRX",
    "USDT-TRC20",
    "USDT-TON",
    "USDT-BEP20",
    "TON",
    "POL",
    "NANO",
];

#[derive(Debug, Clone, Serialize)]
pub struct PanelWalletRow {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub address: String,
    pub has_api_key: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelCardRow {
    pub id: i64,
    pub number: String,
    pub name: String,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelAutoApproveRuleRow {
    pub id: i64,
    pub min_successful_tx: i64,
    pub max_successful_tx: Option<i64>,
    pub auto_approve_delay_minutes: i64,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelPaymentsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub wallets: Vec<PanelWalletRow>,
    pub available_wallet_types: Vec<String>,
    pub cards: Vec<PanelCardRow>,
    pub rules: Vec<PanelAutoApproveRuleRow>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelWalletCreateRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub wallet_type: String,
    #[field(min_length = 4, max_length = 128)]
    pub address: String,
    #[field(default = "", max_length = 128)]
    pub api_key: String,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelWalletDeleteRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub wallet_id: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelCardCreateRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(min_length = 12, max_length = 32)]
    pub number: String,
    #[field(min_length = 1, max_length = 64)]
    pub name: String,
    #[field(default = false)]
    pub active: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelCardActionRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub card_id: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelRuleCreateRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = 0, ge = 0)]
    pub min_successful_tx: i64,
    #[field(ge = 0)]
    pub max_successful_tx: Option<i64>,
    #[field(default = 30, ge = 0)]
    pub auto_approve_delay_minutes: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelRuleToggleRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub rule_id: i64,
    pub is_active: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelRuleDeleteRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub rule_id: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PanelTonPaysStats {
    pub paid_today: i64,
    pub amount_today: i64,
    pub open_invoices: i64,
    pub failed_today: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelTonPaysResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub enabled: bool,
    #[model(default = "standard")]
    pub mode: String,
    pub api_key_masked: String,
    pub custom_key_masked: String,
    pub has_api_key: bool,
    pub has_custom_key: bool,
    pub ready: bool,
    pub deposit_min: i64,
    pub deposit_max: i64,
    pub bonus_enabled: bool,
    pub bonus_percent: i64,
    pub webhook_url: Option<String>,
    pub stats: PanelTonPaysStats,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelTonPaysSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub enabled: Option<bool>,
    #[field(choices("standard", "custom"))]
    pub mode: Option<String>,
    #[field(default = "", max_length = 256)]
    pub api_key: String,
    #[field(default = "", max_length = 256)]
    pub custom_key: String,
    #[field(default = false)]
    pub clear_api_key: bool,
    #[field(default = false)]
    pub clear_custom_key: bool,
    #[field(ge = 0)]
    pub deposit_min: Option<i64>,
    #[field(ge = 0)]
    pub deposit_max: Option<i64>,
    pub bonus_enabled: Option<bool>,
    #[field(ge = 0, le = 100)]
    pub bonus_percent: Option<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelTonPaysTestRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = "standard", choices("standard", "custom"))]
    pub mode: String,
    #[field(default = "", max_length = 256)]
    pub api_key: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PanelAutoCardStats {
    pub pending_invoices: i64,
    pub approved_today: i64,
    pub amount_today: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelAutoCardResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub enabled: bool,
    #[model(default = "safe_mode")]
    pub visibility: String,
    pub card_number: String,
    pub card_name: String,
    pub deposit_min: i64,
    pub deposit_max: i64,
    pub bonus_enabled: bool,
    pub bonus_percent: i64,
    pub webhook_url: Option<String>,
    pub api_key: String,
    pub stats: PanelAutoCardStats,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelAutoCardSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub enabled: Option<bool>,
    #[field(choices("all", "safe_mode"))]
    pub visibility: Option<String>,
    #[field(max_length = 64)]
    pub card_number: Option<String>,
    #[field(max_length = 128)]
    pub card_name: Option<String>,
    #[field(ge = 0)]
    pub deposit_min: Option<i64>,
    #[field(ge = 0)]
    pub deposit_max: Option<i64>,
    pub bonus_enabled: Option<bool>,
    #[field(ge = 0, le = 100)]
    pub bonus_percent: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PanelIrGatewayStats {
    pub paid_today: i64,
    pub amount_today: i64,
    pub open_payments: i64,
    pub failed_today: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelIrGatewayRow {
    pub key: String,
    pub title: String,
    pub enabled: bool,
    pub sandbox: bool,
    pub ready: bool,
    pub has_merchant: bool,
    pub merchant_masked: String,
    pub merchant_pattern: String,
    pub merchant_hint: String,
    pub sandbox_hint: String,
    pub deposit_min: i64,
    pub deposit_max: i64,
    pub bonus_enabled: bool,
    pub bonus_percent: i64,
    pub callback_url: Option<String>,
    pub stats: PanelIrGatewayStats,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelIrGatewaysResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub gateways: Vec<PanelIrGatewayRow>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelIrGatewaySaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(min_length = 1, max_length = 20)]
    pub gateway: String,
    pub enabled: Option<bool>,
    pub sandbox: Option<bool>,
    #[field(default = "", max_length = 64)]
    pub merchant_id: String,
    #[field(default = false)]
    pub clear_merchant: bool,
    #[field(ge = 1000)]
    pub deposit_min: Option<i64>,
    #[field(ge = 1000)]
    pub deposit_max: Option<i64>,
    pub bonus_enabled: Option<bool>,
    #[field(ge = 0, le = 100)]
    pub bonus_percent: Option<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelIrGatewayTestRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(min_length = 1, max_length = 20)]
    pub gateway: String,
    #[field(default = true)]
    pub sandbox: bool,
    #[field(default = "", max_length = 64)]
    pub merchant_id: String,
}
