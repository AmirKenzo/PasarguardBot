use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Map, Value};

use super::common::{PageMeta, PanelRequest};
use super::plans::BUTTON_STYLE_VALUES;
use crate::validate::{Cx, Validate};

pub const RESELLER_STATUSES: [&str; 6] = [
    "active",
    "paused",
    "suspended",
    "usage_capped",
    "admin_paused",
    "expired",
];

fn reseller_statuses() -> Vec<String> {
    RESELLER_STATUSES.iter().map(|s| s.to_string()).collect()
}

fn button_styles() -> Vec<String> {
    BUTTON_STYLE_VALUES.iter().map(|s| s.to_string()).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PanelPanelOption {
    pub code: i64,
    pub name: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct PanelResellerRevenue {
    pub payg: i64,
    pub sales: i64,
    pub total: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelResellerDayPoint {
    pub ts: i64,
    pub payg: i64,
    pub sales: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelResellerRunwayRow {
    pub telegram_id: i64,
    pub balance: i64,
    pub burn_per_hour: i64,
    pub hours_left: Option<f64>,
    pub accounts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelResellerExpiringRow {
    pub code: i64,
    pub telegram_id: i64,
    pub username: String,
    pub status: String,
    pub expiration_time: i64,
    pub purge_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelResellerEventRow {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub account_code: Option<i64>,
    pub telegram_id: Option<i64>,
    pub actor_id: Option<i64>,
    pub actor_role: Option<String>,
    pub data: Map<String, Value>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelResellerOverviewResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub sale_enabled: bool,
    pub total: i64,
    pub by_status: IndexMap<String, i64>,
    pub by_mode: IndexMap<String, i64>,
    pub burn_per_hour: i64,
    pub revenue_today: PanelResellerRevenue,
    pub revenue_7d: PanelResellerRevenue,
    pub revenue_30d: PanelResellerRevenue,
    pub series: Vec<PanelResellerDayPoint>,
    #[model(default = 6)]
    pub low_runway_hours: i64,
    pub at_risk: Vec<PanelResellerRunwayRow>,
    pub expiring: Vec<PanelResellerExpiringRow>,
    pub recent_events: Vec<PanelResellerEventRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelResellerRow {
    pub code: i64,
    pub telegram_id: Option<i64>,
    pub username: Option<String>,
    pub panel_code: Option<i64>,
    pub panel: Option<String>,
    pub panel_admin_id: Option<i64>,
    pub plan_id: Option<i64>,
    pub pricing_mode: String,
    pub purchased_volume: Option<f64>,
    pub data_limit: Option<i64>,
    pub usage_cap_bytes: Option<i64>,
    pub max_users: Option<i64>,
    pub extra_users: Option<i64>,
    pub createtime: Option<i64>,
    pub expiration_time: Option<i64>,
    pub status: String,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellersRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 25, ge = 1, le = 100)]
    pub limit: i64,
    #[field(default = "", max_length = 64)]
    pub q: String,
    #[field(default = "")]
    pub status: String,
    #[field(ge = 1)]
    pub panel_code: Option<i64>,
    #[field(default = "", max_length = 20)]
    pub pricing_mode: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelResellersResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub resellers: Vec<PanelResellerRow>,
    pub panels: Vec<PanelPanelOption>,
    #[model(default = reseller_statuses())]
    pub statuses: Vec<String>,
    pub pricing_modes: Vec<String>,
    pub meta: PageMeta,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelResellerSnapshotRow {
    pub id: i64,
    pub account_code: Option<i64>,
    pub username: Option<String>,
    pub telegram_id: Option<i64>,
    pub kind: String,
    pub used_traffic: i64,
    pub used_bytes: Option<i64>,
    pub billed_amount: i64,
    pub billed_minutes: Option<i64>,
    pub unit_price: Option<f64>,
    pub rate_estimated: bool,
    pub period_start: Option<i64>,
    pub snapshot_at: Option<i64>,
    pub is_debt: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PanelResellerLive {
    pub used_traffic: i64,
    pub data_limit: i64,
    pub total_users: i64,
    pub admin_status: String,
    pub login_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelResellerPlanBrief {
    pub id: i64,
    pub pricing_mode: String,
    pub name: Option<String>,
    pub rate: f64,
    pub enable: bool,
    pub duration: i64,
    pub data_limit_gb: f64,
    pub max_users: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerDetailRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelResellerDetailResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub reseller: Option<PanelResellerRow>,
    pub plan: Option<PanelResellerPlanBrief>,
    pub plan_features: Option<Map<String, Value>>,
    pub live: Option<PanelResellerLive>,
    pub live_error: Option<String>,
    pub balance: Option<i64>,
    pub billed_total: Option<i64>,
    pub runway_hours: Option<f64>,
    pub grace_days_left: Option<i64>,
    pub grace_days: Option<i64>,
    pub actions: Vec<String>,
    pub renew_plans: Vec<PanelResellerPlanBrief>,
    pub change_plans: Vec<PanelResellerPlanBrief>,
    pub snapshots: Vec<PanelResellerSnapshotRow>,
    pub events: Vec<PanelResellerEventRow>,
    #[model(default = reseller_statuses())]
    pub statuses: Vec<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerUpdateRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    pub status: Option<String>,
    #[field(ge = 0)]
    pub usage_cap_gb: Option<f64>,
    #[field(default = 0, ge = 0)]
    pub max_users: i64,
    #[field(default = 0, ge = 0)]
    pub extend_days: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerCodeRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerDeleteRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    #[field(default = "", max_length = 64)]
    pub confirm_username: String,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerRenewRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    pub plan_id: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerExtendRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    #[field(ge = 1, le = 3650)]
    pub days: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerUsageCapRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    #[field(ge = 0, le = 1_000_000)]
    pub usage_cap_gb: Option<f64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerMaxUsersRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    #[field(ge = 0, le = 1_000_000)]
    pub max_users: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerDataLimitRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    #[field(ge = 0, le = 1_000_000)]
    pub set_gb: Option<f64>,
    #[field(gt = 0, le = 1_000_000)]
    pub add_gb: Option<f64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerChangePlanRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub code: i64,
    #[field(gt = 0)]
    pub plan_id: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelResellerPasswordResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerLedgerRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 25, ge = 1, le = 100)]
    pub limit: i64,
    pub account_code: Option<i64>,
    pub telegram_id: Option<i64>,
    #[field(ge = 0)]
    pub since: Option<i64>,
    #[field(ge = 0)]
    pub until: Option<i64>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelResellerLedgerResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub rows: Vec<PanelResellerSnapshotRow>,
    pub total_billed: i64,
    pub meta: PageMeta,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerEventsRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 25, ge = 1, le = 100)]
    pub limit: i64,
    pub account_code: Option<i64>,
    pub telegram_id: Option<i64>,
    #[field(default, max_length = 30)]
    pub kinds: Vec<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelResellerEventsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub events: Vec<PanelResellerEventRow>,
    pub kinds: Vec<String>,
    pub meta: PageMeta,
}

#[derive(Debug, Clone, Serialize, Validate)]
pub struct PanelResellerGlobalSettings {
    #[field(default = false)]
    pub sale_mode: bool,
    #[field(default = 0, ge = 0)]
    pub min_wallet_balance: i64,
    #[field(default = 7, ge = 1, le = 365)]
    pub grace_days: i64,
    #[field(default = 6, ge = 1, le = 720)]
    pub low_balance_hours: i64,
    #[field(default = true)]
    pub usage_debt: bool,
    #[field(default = true)]
    pub expiry_reminder: bool,
    pub expiry_reminder_days: Option<Vec<i64>>,
}

impl Default for PanelResellerGlobalSettings {
    fn default() -> Self {
        Self {
            sale_mode: false,
            min_wallet_balance: 0,
            grace_days: 7,
            low_balance_hours: 6,
            usage_debt: true,
            expiry_reminder: true,
            expiry_reminder_days: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Validate)]
pub struct PanelResellerButtons {
    #[field(default = true)]
    pub credentials: bool,
    #[field(default = true)]
    pub change_password: bool,
    #[field(default = true)]
    pub toggle_status: bool,
    #[field(default = true)]
    pub usage_report: bool,
    #[field(default = true)]
    pub usage_cap: bool,
    #[field(default = true)]
    pub buy_user_capacity: bool,
    pub extra_days: Option<bool>,
    pub extra_volume: Option<bool>,
    #[field(default = true)]
    pub delete: bool,
}

impl Default for PanelResellerButtons {
    fn default() -> Self {
        Self {
            credentials: true,
            change_password: true,
            toggle_status: true,
            usage_report: true,
            usage_cap: true,
            buy_user_capacity: true,
            extra_days: None,
            extra_volume: None,
            delete: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Validate)]
pub struct PanelResellerPanelSettings {
    pub code: i64,
    #[field(default = "")]
    pub name: String,
    #[field(default = true)]
    pub enable: bool,
    #[field(default = true)]
    pub sale_enabled: bool,
    #[field(default = false)]
    pub capacity_enabled: bool,
    #[field(default = 0, ge = 0)]
    pub capacity_price_per_user: i64,
    #[field(default)]
    pub buttons: PanelResellerButtons,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelResellerSettingsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub settings: PanelResellerGlobalSettings,
    pub panels: Vec<PanelResellerPanelSettings>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerSettingsSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub settings: Option<PanelResellerGlobalSettings>,
    #[field(max_length = 200)]
    pub panels: Option<Vec<PanelResellerPanelSettings>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelResellerPlanRow {
    pub id: i64,
    pub panel_code: i64,
    pub panel: Option<String>,
    pub pricing_mode: String,
    pub price: f64,
    pub unit_price: f64,
    pub min_volume: f64,
    pub max_volume: f64,
    pub volume_step: f64,
    pub data_limit_gb: f64,
    pub max_users: i64,
    pub duration: i64,
    pub role_id: i64,
    pub role_name: Option<String>,
    pub enable: bool,
    pub display_button_text: Option<String>,
    pub button_style: Option<String>,
    #[serde(serialize_with = "crate::json::ser::opt_int_as_string")]
    pub button_icon: Option<i64>,
    pub linked_accounts: i64,
    pub addon_day_price: f64,
    pub addon_gb_price: f64,
    pub addon_user_price: f64,
    pub features: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelResellerPlansResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub plans: Vec<PanelResellerPlanRow>,
    pub panels: Vec<PanelPanelOption>,
    pub pricing_modes: Vec<String>,
    #[model(default = button_styles())]
    pub button_styles: Vec<String>,
}

fn sent_float(value: &Value, cx: &mut Cx) -> Option<Option<f64>> {
    f64::validate(value, cx).map(Some)
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerPlanSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub plan_id: Option<i64>,
    #[field(gt = 0)]
    pub panel_code: i64,
    #[field(default = "fixed")]
    pub pricing_mode: String,
    #[field(default = 0.0, ge = 0)]
    pub price: f64,
    #[field(default = 0.0, ge = 0)]
    pub unit_price: f64,
    #[field(default = 0.0, ge = 0)]
    pub min_volume: f64,
    #[field(default = 0.0, ge = 0)]
    pub max_volume: f64,
    #[field(default = 1.0, gt = 0)]
    pub volume_step: f64,
    #[field(ge = 0)]
    pub data_limit_gb: Option<f64>,
    #[field(default = 0, ge = 0)]
    pub max_users: i64,
    #[field(default = 0, ge = 0)]
    pub duration: i64,
    #[field(gt = 0)]
    pub role_id: i64,
    #[field(default = "", max_length = 64)]
    pub role_name: String,
    #[field(default = true)]
    pub enable: bool,
    #[field(default = "", max_length = 64)]
    pub display_button_text: String,
    #[field(default = "", max_length = 20)]
    pub button_style: String,
    #[field(default = "", max_length = 64)]
    pub button_icon: String,
    #[field(default = true)]
    pub notify_resellers: bool,
    #[field(default, with = sent_float, ge = 0)]
    pub addon_day_price: Option<f64>,
    #[field(default, with = sent_float, ge = 0)]
    pub addon_gb_price: Option<f64>,
    #[field(default, with = sent_float, ge = 0)]
    pub addon_user_price: Option<f64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerPlanDeleteRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub plan_id: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelResellerRolesRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(gt = 0)]
    pub panel_code: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelResellerRole {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelResellerRolesResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub roles: Vec<PanelResellerRole>,
}
