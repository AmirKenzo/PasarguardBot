use axum::extract::State;

use crate::auth::panel;
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::panel::common::PanelRequest;
use crate::models::panel::dashboard::{PanelDashboardResponse, PanelDayPoint, PanelMeResponse, PanelStats};
use crate::panel_ops::finance;
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/panel/me", panel_me)
        .post("/panel/dashboard", panel_dashboard)
}

async fn panel_me(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelMeResponse>> {
    let db = &state.app.db;
    panel::run(&state, &caller, &payload, |actor| async move {
        let badges = finance::sidebar_badges(db).await?;
        Ok(PanelMeResponse {
            user_id: actor.user_id,
            username: actor.username(),
            badges,
            ..PanelMeResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn panel_dashboard(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelDashboardResponse>> {
    let db = &state.app.db;
    panel::run(&state, &caller, &payload, |_| async move {
        let (stats, series, badges) = tokio::try_join!(
            finance::dashboard_stats(db),
            finance::daily_series(db, 14),
            finance::sidebar_badges(db),
        )?;
        Ok(PanelDashboardResponse {
            stats: PanelStats {
                users_total: stats.users_total,
                users_blocked: stats.users_blocked,
                users_today: stats.users_today,
                wallet_total: stats.wallet_total,
                services_total: stats.services_total,
                services_active: stats.services_active,
                services_expired: stats.services_expired,
                income_today: stats.income_today,
                income_month: stats.income_month,
                pending_tx: stats.pending_tx,
                panels_total: stats.panels_total,
                resellers_active: stats.resellers_active,
            },
            series: series
                .into_iter()
                .map(|point| PanelDayPoint {
                    ts: point.ts,
                    revenue: point.revenue,
                    signups: point.signups,
                })
                .collect(),
            badges,
            ..PanelDashboardResponse::default()
        })
    })
    .await
    .map(Json)
}
