use serde::Serialize;

use super::common::{PageMeta, PanelRequest};
use crate::validate::Validate;

pub const BUTTON_STYLE_VALUES: [&str; 4] = ["", "primary", "success", "danger"];
pub const PLAN_TYPES: [&str; 2] = ["volume", "fair_usage"];
pub const RESET_STRATEGIES: [&str; 5] = ["no_reset", "day", "week", "month", "year"];

fn owned(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelPlanRow {
    pub id: i64,
    pub panel_code: i64,
    pub panel: Option<String>,
    pub storage: f64,
    pub duration: i64,
    pub price: f64,
    pub plan_type: String,
    pub data_limit_reset_strategy: String,
    pub ip_limit: i64,
    pub display_button_text: Option<String>,
    pub button_style: Option<String>,
    #[serde(serialize_with = "crate::json::ser::opt_int_as_string")]
    pub button_icon: Option<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelPlansRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 25, ge = 1, le = 100)]
    pub limit: i64,
    #[field(default = "")]
    pub panel: String,
    #[field(default = "newest")]
    pub sort: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelPlansResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub plans: Vec<PanelPlanRow>,
    pub meta: PageMeta,
    #[model(default = owned(&PLAN_TYPES))]
    pub plan_types: Vec<String>,
    #[model(default = owned(&RESET_STRATEGIES))]
    pub reset_strategies: Vec<String>,
    #[model(default = owned(&BUTTON_STYLE_VALUES))]
    pub button_styles: Vec<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelPlanSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub plan_id: Option<i64>,
    #[field(gt = 0)]
    pub panel_code: i64,
    #[field(default = 0.0, ge = 0)]
    pub storage: f64,
    #[field(gt = 0)]
    pub duration: i64,
    #[field(ge = 0)]
    pub price: f64,
    #[field(default = "volume")]
    pub plan_type: String,
    #[field(default = "no_reset")]
    pub data_limit_reset_strategy: String,
    #[field(default = 0, ge = 0)]
    pub ip_limit: i64,
    #[field(default = "", max_length = 64)]
    pub display_button_text: String,
    #[field(default = "", max_length = 20)]
    pub button_style: String,
    #[field(default = "", max_length = 64)]
    pub button_icon: String,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelPlanDeleteRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub plan_id: i64,
}
