use std::cmp::Reverse;

use axum::extract::State;
use chrono::NaiveDate;
use pgb_domain::pyfmt::py_round;
use pgb_services::webapp::usage_chart::{
    CHART_SERIES_COLORS, PERIOD_OPTIONS, compute_usage_trend, fetch_day_node_usage, fetch_usage_chart_series,
};

use super::auth::{Rejection, authenticate, reply};
use super::services::{GENERIC_ERROR, ensure_service_action, panel_userid, resolve_owned_service};
use crate::extract::{Body, Caller};
use crate::models::webapp::usage_chart::{
    WebAppUsageChartDayItem, WebAppUsageChartNodeItem, WebAppUsageChartRequest, WebAppUsageChartResponse,
    WebAppUsageChartSeriesItem,
};
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new().post("/webapp/services/usage-chart", get_webapp_usage_chart)
}

fn iso(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

fn parse_iso_date(text: &str) -> Result<NaiveDate, Rejection> {
    let valid = text.len() == 10 && text.as_bytes()[4] == b'-' && text.as_bytes()[7] == b'-'
        || text.len() == 8 && text.bytes().all(|b| b.is_ascii_digit());
    let parsed = if !valid {
        None
    } else if text.len() == 8 {
        NaiveDate::parse_from_str(text, "%Y%m%d").ok()
    } else {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
    };
    parsed.ok_or_else(|| Rejection::user(format!("Invalid isoformat string: '{text}'")))
}

async fn get_webapp_usage_chart(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppUsageChartRequest>,
) -> Json<WebAppUsageChartResponse> {
    let outcome = async {
        let user_id = authenticate(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let (service, panel) = resolve_owned_service(&state, request.code, user_id).await?;
        ensure_service_action(&state, &service, &panel, "usage_chart").await?;
        let days = if PERIOD_OPTIONS.contains(&request.days) {
            request.days
        } else {
            7
        };
        let panel_userid = panel_userid(&service)?;

        if let Some(day) = request.day.as_deref().filter(|day| !day.is_empty()) {
            let day = parse_iso_date(day)?;
            let points = fetch_day_node_usage(&panel, panel_userid, day).await?;
            let day_total: i64 = points.iter().map(|(_, value)| value).sum();
            let nodes = points
                .into_iter()
                .map(|(name, value)| WebAppUsageChartNodeItem {
                    percent: if day_total != 0 {
                        py_round(value as f64 / day_total as f64 * 100.0)
                    } else {
                        0
                    },
                    name,
                    bytes: value,
                })
                .collect();
            return Ok(WebAppUsageChartResponse {
                ok: true,
                mode: "day".into(),
                days,
                page: request.page,
                day_total_bytes: Some(day_total),
                nodes,
                ..WebAppUsageChartResponse::default()
            });
        }

        let (dates, node_daily, daily) = fetch_usage_chart_series(&panel, panel_userid, days).await?;
        let daily_points = daily
            .iter()
            .map(|(day, value)| WebAppUsageChartDayItem {
                date: iso(*day),
                bytes: *value,
            })
            .collect();
        let mut nodes: Vec<_> = node_daily.iter().collect();
        nodes.sort_by_key(|(_, days)| Reverse(days.values().sum::<i64>()));
        let mut series = Vec::new();
        for (index, (name, day_map)) in nodes.into_iter().enumerate() {
            if day_map.values().sum::<i64>() <= 0 {
                continue;
            }
            series.push(WebAppUsageChartSeriesItem {
                name: name.clone(),
                color: CHART_SERIES_COLORS[index % CHART_SERIES_COLORS.len()].to_string(),
                points: dates
                    .iter()
                    .map(|day| WebAppUsageChartDayItem {
                        date: iso(*day),
                        bytes: day_map.get(day).copied().unwrap_or(0),
                    })
                    .collect(),
            });
        }
        let period_total: i64 = daily.iter().map(|(_, value)| value).sum();
        let average = if daily.is_empty() {
            0
        } else {
            period_total.div_euclid(daily.len() as i64)
        };
        let (peak_day, peak_value) = daily
            .iter()
            .fold(None::<(NaiveDate, i64)>, |best, (day, value)| match best {
                Some((_, best_value)) if best_value >= *value => best,
                _ => Some((*day, *value)),
            })
            .unwrap_or_else(|| (pgb_core::time::local_now().date_naive(), 0));
        let (trend_percent, trend) = compute_usage_trend(&daily);
        Ok(WebAppUsageChartResponse {
            ok: true,
            mode: "chart".into(),
            days,
            page: 0,
            total_pages: 1,
            daily_points,
            available_nodes: series.iter().map(|item| item.name.clone()).collect(),
            series,
            trend_percent: Some(trend_percent),
            trend_direction: Some(trend.as_str().to_string()),
            period_total_bytes: Some(period_total),
            avg_daily_bytes: Some(average),
            peak_date: Some(iso(peak_day)),
            peak_value_bytes: Some(peak_value),
            ..WebAppUsageChartResponse::default()
        })
    }
    .await;
    reply(outcome, "Webapp get_webapp_usage_chart", GENERIC_ERROR)
}
