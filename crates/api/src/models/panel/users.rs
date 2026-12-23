use indexmap::IndexMap;
use serde::Serialize;

use super::common::{PageMeta, PanelRequest};
use crate::validate::Validate;

#[derive(Debug, Clone, Serialize)]
pub struct PanelUserRow {
    pub id: i64,
    pub status: Option<String>,
    pub state: String,
    pub number: Option<String>,
    pub balance: i64,
    pub joined_at: Option<i64>,
    pub services: i64,
    pub is_new: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelUsersRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 25, ge = 1, le = 100)]
    pub limit: i64,
    #[field(default = "", max_length = 64)]
    pub q: String,
    #[field(default = "")]
    pub state: String,
    #[field(default = "newest")]
    pub sort: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelUsersResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub users: Vec<PanelUserRow>,
    pub meta: PageMeta,
    pub new_count: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelUsersStatsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub new_24h: i64,
    pub new_prev_24h: i64,
    pub new_7d: i64,
    pub new_daily: Vec<i64>,
    pub new_buyers_24h: i64,
    pub active: i64,
    pub total: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelUserServiceRow {
    pub code: i64,
    pub username: Option<String>,
    pub panel: Option<String>,
    pub package_size: Option<f64>,
    pub expiration_time: Option<i64>,
    pub enable: bool,
    pub is_test: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelUserTransactionRow {
    pub id: i64,
    pub amount: i64,
    pub status: Option<String>,
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelUserDetailRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub user_id: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelUserDetailResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub user: Option<PanelUserRow>,
    pub services: Vec<PanelUserServiceRow>,
    pub transactions: Vec<PanelUserTransactionRow>,
    pub referrals: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelUserBalanceRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub user_id: i64,
    pub delta: i64,
    #[field(default = true)]
    pub notify: bool,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelUserBalanceResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub balance: Option<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelUserWalletHistoryRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub user_id: i64,
    #[field(default = "all", choices("all", "in", "out", "admin"))]
    pub kind: String,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 25, ge = 1, le = 100)]
    pub limit: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelUserWalletEntryRow {
    pub id: i64,
    pub delta: i64,
    pub balance_before: Option<i64>,
    pub balance_after: Option<i64>,
    pub reason: String,
    pub ref_type: Option<String>,
    pub ref_id: Option<String>,
    pub actor_id: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelUserWalletHistoryResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub entries: Vec<PanelUserWalletEntryRow>,
    pub meta: PageMeta,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelUserBlockRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub user_id: i64,
    pub blocked: bool,
    #[field(default = true)]
    pub notify: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelUserPhoneRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub user_id: i64,
    #[field(max_length = 32)]
    pub phone: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelUserPhoneResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub number: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelUserMessageRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub user_id: i64,
    #[field(min_length = 1, max_length = 4000)]
    pub text: String,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelTransferAdminsRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub user_id: i64,
    pub panel_code: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelTransferAdminRow {
    pub username: String,
    pub total_users: i64,
    pub status: Option<String>,
    pub note: Option<String>,
    pub suggested: bool,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelTransferAdminsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub current_admin: Option<String>,
    pub admins: Vec<PanelTransferAdminRow>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelTransferPreviewRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub user_id: i64,
    pub panel_code: i64,
    #[field(min_length = 1, max_length = 64)]
    pub source_admin: String,
    #[field(default = "", max_length = 64)]
    pub target_admin: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelTransferConflictRow {
    pub username: String,
    pub owner_id: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelTransferUnlimitedRow {
    pub username: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelTransferPreviewResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub target_admin: Option<String>,
    pub total_users: i64,
    pub status_counts: IndexMap<String, i64>,
    pub active_users: i64,
    pub will_create: i64,
    pub already_linked: i64,
    pub conflicts: Vec<PanelTransferConflictRow>,
    pub conflicts_total: i64,
    pub unlimited_total: i64,
    pub unlimited: Vec<PanelTransferUnlimitedRow>,
    pub active_used_traffic: i64,
    pub active_data_limit: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelTransferStartRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub user_id: i64,
    pub panel_code: i64,
    #[field(min_length = 1, max_length = 64)]
    pub source_admin: String,
    #[field(default = "", max_length = 64)]
    pub target_admin: String,
    #[field(default = false)]
    pub notify: bool,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelTransferStartResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub job_id: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelTransferStatusRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(min_length = 1, max_length = 64)]
    pub job_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelTransferResultRow {
    pub username: String,
    pub panel_user_id: i64,
    pub result: String,
    pub reason: Option<String>,
    pub service_code: Option<i64>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelTransferStatusResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    #[model(default = "running")]
    pub state: String,
    #[model(default = "fetch")]
    pub phase: String,
    pub total: i64,
    pub processed: i64,
    pub skipped_inactive: i64,
    pub remaining_active_on_source: Option<i64>,
    pub counts: IndexMap<String, i64>,
    pub source_admin: Option<String>,
    pub target_admin: Option<String>,
    pub panel_name: Option<String>,
    pub job_error: Option<String>,
    pub rows: Vec<PanelTransferResultRow>,
}
