use serde::Serialize;

use super::common::{PageMeta, PanelRequest};
use crate::validate::Validate;

#[derive(Debug, Clone, Serialize)]
pub struct PanelDiscountRow {
    pub id: i64,
    pub code: String,
    pub discount_percentage: i64,
    pub usage_limit: i64,
    pub times_used: i64,
    pub per_user_limit: Option<i64>,
    pub expiration_date: Option<i64>,
    pub user_id: Option<i64>,
    pub is_public: bool,
    pub expired: bool,
    pub exhausted: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelDiscountsRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 25, ge = 1, le = 100)]
    pub limit: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelDiscountsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub discounts: Vec<PanelDiscountRow>,
    pub meta: PageMeta,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelDiscountSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code_id: Option<i64>,
    #[field(pattern = r"^[A-Za-z0-9_\-]{2,40}$")]
    pub code: String,
    #[field(ge = 1, le = 100)]
    pub discount_percentage: i64,
    #[field(default = 1, ge = 1, le = 2_147_483_647)]
    pub usage_limit: i64,
    /// 0 removes the limit, leaving it out keeps the saved one.
    #[field(ge = 0, le = 2_147_483_647)]
    pub per_user_limit: Option<i64>,
    #[field(ge = 0)]
    pub expires_days: Option<i64>,
    pub user_id: Option<i64>,
    #[field(default = true)]
    pub is_public: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelDiscountDeleteRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code_id: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelReferralSettings {
    pub referral_enabled: bool,
    pub referral_reward_amount: i64,
    pub referral_reward_mode: String,
    pub referral_reward_percent: i64,
    pub referral_reward_max: i64,
    pub referral_bonus_amount: i64,
    pub referral_bonus_mode: String,
    pub referral_bonus_percent: i64,
    pub referral_bonus_max: i64,
    pub referral_reward_destination: String,
    pub referral_withdraw_enabled: bool,
    pub referral_withdraw_min: i64,
    pub referral_transfer_enabled: bool,
    pub referral_banner_text: Option<String>,
}

impl Default for PanelReferralSettings {
    fn default() -> Self {
        Self {
            referral_enabled: true,
            referral_reward_amount: 0,
            referral_reward_mode: "fixed".into(),
            referral_reward_percent: 10,
            referral_reward_max: 0,
            referral_bonus_amount: 0,
            referral_bonus_mode: "fixed".into(),
            referral_bonus_percent: 5,
            referral_bonus_max: 0,
            referral_reward_destination: "wallet".into(),
            referral_withdraw_enabled: false,
            referral_withdraw_min: 50000,
            referral_transfer_enabled: true,
            referral_banner_text: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelReferralRewardRow {
    pub id: i64,
    pub referrer_id: Option<i64>,
    pub referred_id: Option<i64>,
    pub reward_amount: i64,
    pub bonus_amount: i64,
    pub base_amount: Option<i64>,
    pub reward_percent: Option<i64>,
    pub bonus_percent: Option<i64>,
    pub status: Option<String>,
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelReferralRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 25, ge = 1, le = 100)]
    pub limit: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelReferralResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub settings: PanelReferralSettings,
    pub rewards: Vec<PanelReferralRewardRow>,
    pub meta: PageMeta,
    pub total_rewarded: i64,
    pub total_paid: i64,
    pub total_bonus: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelReferralSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = true)]
    pub referral_enabled: bool,
    #[field(default = 0, ge = 0)]
    pub referral_reward_amount: i64,
    #[field(default = "fixed", choices("fixed", "percent"))]
    pub referral_reward_mode: String,
    #[field(default = 10, ge = 1, le = 100)]
    pub referral_reward_percent: i64,
    #[field(default = 0, ge = 0)]
    pub referral_reward_max: i64,
    #[field(default = 0, ge = 0)]
    pub referral_bonus_amount: i64,
    #[field(default = "fixed", choices("fixed", "percent"))]
    pub referral_bonus_mode: String,
    #[field(default = 5, ge = 1, le = 100)]
    pub referral_bonus_percent: i64,
    #[field(default = 0, ge = 0)]
    pub referral_bonus_max: i64,
    #[field(default = "wallet", choices("wallet", "earnings"))]
    pub referral_reward_destination: String,
    #[field(default = false)]
    pub referral_withdraw_enabled: bool,
    #[field(default = 50000, ge = 0)]
    pub referral_withdraw_min: i64,
    #[field(default = true)]
    pub referral_transfer_enabled: bool,
    #[field(default = "", max_length = 4096)]
    pub referral_banner_text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelReferralPayoutRow {
    pub id: i64,
    pub user_id: i64,
    pub amount: i64,
    pub method: String,
    pub status: String,
    pub card_number: Option<String>,
    pub card_holder: Option<String>,
    pub admin_id: Option<i64>,
    pub admin_note: Option<String>,
    pub created_at: Option<i64>,
    pub reviewed_at: Option<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelReferralPayoutsRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 25, ge = 1, le = 100)]
    pub limit: i64,
    #[field(default = "", max_length = 20)]
    pub status: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelReferralPayoutsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub payouts: Vec<PanelReferralPayoutRow>,
    pub meta: PageMeta,
    pub pending_count: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelReferralPayoutSettleRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(ge = 1)]
    pub id: i64,
    pub paid: bool,
    #[field(default = "", max_length = 500)]
    pub note: String,
}
