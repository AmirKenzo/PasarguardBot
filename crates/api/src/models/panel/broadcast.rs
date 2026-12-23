use serde::Serialize;

use super::common::PanelRequest;
use crate::validate::Validate;

pub const TARGET_MODES: [&str; 3] = ["all", "active", "users_with_active_service"];

#[derive(Debug, Clone, Serialize)]
pub struct PanelBroadcastJobRow {
    pub id: i64,
    pub text: String,
    pub target_mode: String,
    pub total_targets: i64,
    pub sent_ok: i64,
    pub sent_fail: i64,
    pub status: Option<String>,
    pub created_at: Option<i64>,
    pub can_pause: bool,
    pub can_resume: bool,
    pub can_cancel: bool,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelBroadcastResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub jobs: Vec<PanelBroadcastJobRow>,
    #[model(default = TARGET_MODES.iter().map(|mode| mode.to_string()).collect::<Vec<_>>())]
    pub target_modes: Vec<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelBroadcastSendRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(min_length = 1, max_length = 4000)]
    pub text: String,
    #[field(default = "all")]
    pub target_mode: String,
    #[field(default = 300, ge = 0, le = 60000)]
    pub delay_ms: i64,
    #[field(default = 50, ge = 1, le = 500)]
    pub batch_size: i64,
    #[field(default = 2000, ge = 0, le = 600000)]
    pub batch_delay_ms: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelBroadcastJobRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub job_id: i64,
}
