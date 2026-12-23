use axum::extract::State;
use pgb_domain::format::periods::last_days_start_ts;
use pgb_domain::repo;
use serde_json::{Map, Value};

use crate::auth::panel;
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::panel::reports::{
    PanelRankRow, PanelReportTotals, PanelReportsRequest, PanelReportsResponse, REPORT_PERIODS,
};
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;
use pgb_services::payments::stats::{self, IR_GATEWAYS, PaidWindow};

pub fn router() -> Router {
    Router::new().post("/panel/reports", reports)
}

fn period_days(period: &str) -> Option<i64> {
    match period {
        "today" => Some(1),
        "3d" => Some(3),
        "week" => Some(7),
        "month" => Some(30),
        "quarter" => Some(90),
        "year" => Some(365),
        _ => None,
    }
}

fn period_start(period: &str) -> i64 {
    if period == "all" {
        return 0;
    }
    last_days_start_ts(period_days(period).unwrap_or(1))
}

fn ranked(rows: Vec<(i64, i64, i64)>) -> Vec<PanelRankRow> {
    rows.into_iter()
        .zip(1..)
        .map(|((user_id, amount, count), rank)| PanelRankRow {
            rank,
            user_id: Some(user_id),
            amount,
            count,
        })
        .collect()
}

async fn reports(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelReportsRequest>,
) -> ApiResult<Json<PanelReportsResponse>> {
    let db = &state.app.db;
    let requested = payload.period.clone();
    panel::run(&state, &caller, &payload.auth, |_| async move {
        let period = if REPORT_PERIODS.contains(&requested.as_str()) {
            requested
        } else {
            "today".to_string()
        };
        let start = period_start(&period);
        let since = PaidWindow {
            start_ts: (start != 0).then_some(start),
            ..PaidWindow::default()
        };
        let (
            top_recharge,
            top_spenders,
            top_configs,
            breakdown,
            gateways,
            service_stats,
            new_users,
        ) = tokio::join!(
            stats::top_users(db, since, 10, true),
            stats::top_users(db, since, 10, false),
            repo::services::get_top_customers_by_config_count(db, 10),
            repo::transactions::get_breakdown(db, start, None),
            stats::gateway_totals(db, since),
            repo::services::get_period_stats(db, start, None),
            repo::user::count_since(db, start),
        );
        let (top_recharge, top_spenders, breakdown, gateways, new_users) = (
            top_recharge?,
            top_spenders?,
            breakdown?,
            gateways?,
            new_users?,
        );
        let breakdown_value = |key: &str| {
            breakdown
                .iter()
                .find(|(name, _)| name == key)
                .map_or(0, |(_, value)| *value)
        };

        let mut ir_gateway_sums = Map::new();
        for key in IR_GATEWAYS {
            ir_gateway_sums.insert(key.into(), Value::from(gateways.get(key).total_amount));
        }
        let total = gateways.get("total");
        Ok(PanelReportsResponse {
            period_start: start,
            totals: PanelReportTotals {
                new_users,
                services_sold: service_stats.paid_period,
                test_services: service_stats.test_period,
                manual_approved_sum: gateways.get("manual").total_amount,
                auto_approved_sum: gateways.get("auto").total_amount,
                crypto_approved_sum: gateways.get("crypto").total_amount,
                stars_approved_sum: gateways.get("stars").total_amount,
                tonpays_approved_sum: gateways.get("tonpays").total_amount,
                ir_gateway_sums,
                total_revenue: total.total_amount,
                pending_sum: breakdown_value("manual_pending_total_sum"),
                pending_count: breakdown_value("manual_pending_total_count"),
            },
            top_recharge: ranked(top_recharge),
            top_spenders: ranked(top_spenders),
            top_service_counts: top_configs
                .into_iter()
                .zip(1..)
                .map(|((user_id, count), rank)| PanelRankRow {
                    rank,
                    user_id,
                    amount: 0,
                    count,
                })
                .collect(),
            period,
            ..PanelReportsResponse::default()
        })
    })
    .await
    .map(Json)
}
