use serde::Serialize;
use serde_json::{Map, Value};

use crate::models::panel::common::{PageMeta, PagedRequest, PanelRequest};
use crate::validate::Validate;

pub const REPORT_PERIODS: [&str; 7] = ["today", "3d", "week", "month", "quarter", "year", "all"];

#[derive(Debug, Clone, Serialize)]
pub struct PanelRankRow {
    pub rank: i64,
    pub user_id: Option<i64>,
    pub amount: i64,
    pub count: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PanelReportTotals {
    pub new_users: i64,
    pub services_sold: i64,
    pub test_services: i64,
    pub manual_approved_sum: i64,
    pub auto_approved_sum: i64,
    pub crypto_approved_sum: i64,
    pub stars_approved_sum: i64,
    pub tonpays_approved_sum: i64,
    pub ir_gateway_sums: Map<String, Value>,
    pub total_revenue: i64,
    pub pending_sum: i64,
    pub pending_count: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelReportsRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = "today")]
    pub period: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelReportsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    #[model(default = "today")]
    pub period: String,
    pub period_start: i64,
    #[model(default = REPORT_PERIODS.iter().map(|p| p.to_string()).collect::<Vec<String>>())]
    pub periods: Vec<String>,
    pub totals: PanelReportTotals,
    pub top_recharge: Vec<PanelRankRow>,
    pub top_spenders: Vec<PanelRankRow>,
    pub top_service_counts: Vec<PanelRankRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelAuditRow {
    pub id: i64,
    pub actor_id: Option<i64>,
    pub actor_username: Option<String>,
    pub action: String,
    pub target_type: Option<String>,
    pub target_id: Option<String>,
    pub detail: Option<Map<String, Value>>,
    pub ip: Option<String>,
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelAuditRequest {
    #[field(flatten)]
    pub paged: PagedRequest,
    #[field(default = "", max_length = 64)]
    pub action: String,
    pub actor_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelAuditResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub entries: Vec<PanelAuditRow>,
    pub actions: Vec<String>,
    pub meta: PageMeta,
}
