use serde::Serialize;

use crate::validate::Validate;

#[derive(Debug, Clone, Serialize)]
pub struct WebAppUsageChartDayItem {
    pub date: String,
    pub bytes: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebAppUsageChartSeriesItem {
    pub name: String,
    pub color: String,
    pub points: Vec<WebAppUsageChartDayItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebAppUsageChartNodeItem {
    pub name: String,
    pub bytes: i64,
    pub percent: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct WebAppUsageChartRequest {
    pub code: i64,
    #[field(default = 7, ge = 1, le = 30)]
    pub days: i64,
    #[field(default = 0, ge = 0)]
    pub page: i64,
    pub day: Option<String>,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppUsageChartResponse {
    pub ok: bool,
    #[model(default = "chart")]
    pub mode: String,
    #[model(default = 7)]
    pub days: i64,
    pub page: i64,
    #[model(default = 1)]
    pub total_pages: i64,
    pub daily_points: Vec<WebAppUsageChartDayItem>,
    pub series: Vec<WebAppUsageChartSeriesItem>,
    pub available_nodes: Vec<String>,
    pub trend_percent: Option<f64>,
    pub trend_direction: Option<String>,
    pub period_total_bytes: Option<i64>,
    pub avg_daily_bytes: Option<i64>,
    pub peak_date: Option<String>,
    pub peak_value_bytes: Option<i64>,
    pub day_total_bytes: Option<i64>,
    pub nodes: Vec<WebAppUsageChartNodeItem>,
    pub error: Option<String>,
}
