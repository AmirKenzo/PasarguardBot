use serde::Serialize;

use crate::models::panel::common::PanelRequest;
use crate::validate::Validate;

#[derive(Debug, Clone, Default, Serialize)]
pub struct PanelSystemMetrics {
    pub cpu_percent: f64,
    pub cpu_cores: i64,
    pub ram_percent: f64,
    pub ram_used: i64,
    pub ram_total: i64,
    pub disk_percent: f64,
    pub disk_used: i64,
    pub disk_total: i64,
    pub python: Option<String>,
    pub platform: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PanelVersions {
    pub app: Option<String>,
    pub telethon: Option<String>,
    pub telethon_layer: Option<String>,
    pub fastapi: Option<String>,
    pub pasarguard: Option<String>,
    pub database: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelScheduledJob {
    pub id: String,
    pub last_run: Option<String>,
    pub next_run: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelPanelOption {
    pub code: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelToolsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub metrics: PanelSystemMetrics,
    pub versions: PanelVersions,
    pub jobs: Vec<PanelScheduledJob>,
    pub panels: Vec<PanelPanelOption>,
    pub backup_supported: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelBulkIncreaseRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = "all")]
    pub panel: String,
    #[field(gt = 0)]
    pub volume_gb: Option<f64>,
    #[field(gt = 0)]
    pub days: Option<i64>,
    #[field(default = false)]
    pub confirm: bool,
}
