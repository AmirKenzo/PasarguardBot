use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Default, Serialize)]
pub struct PanelStats {
    pub users_total: i64,
    pub users_blocked: i64,
    pub users_today: i64,
    pub wallet_total: i64,
    pub services_total: i64,
    pub services_active: i64,
    pub services_expired: i64,
    pub income_today: i64,
    pub income_month: i64,
    pub pending_tx: i64,
    pub panels_total: i64,
    pub resellers_active: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelDayPoint {
    pub ts: i64,
    pub revenue: i64,
    pub signups: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelDashboardResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub stats: PanelStats,
    pub series: Vec<PanelDayPoint>,
    pub badges: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelMeResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub user_id: i64,
    pub username: String,
    pub badges: Map<String, Value>,
}
