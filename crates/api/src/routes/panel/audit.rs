use axum::extract::State;
use pgb_services::payments::support::py_str;
use serde_json::{Map, Value};

use crate::auth::panel;
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::json;
use crate::models::panel::common::page_meta;
use crate::models::panel::reports::{PanelAuditRequest, PanelAuditResponse, PanelAuditRow};
use crate::panel_ops::finance;
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new().post("/panel/audit", list_audit)
}

fn text_detail(text: &str) -> Map<String, Value> {
    let mut detail = Map::new();
    detail.insert("text".into(), Value::String(text.chars().take(160).collect()));
    detail
}

fn detail(raw: Option<&str>) -> Option<Map<String, Value>> {
    let raw = raw.filter(|raw| !raw.is_empty())?;
    match json::loads_str(raw) {
        Ok(Value::Object(map)) => Some(map),
        Ok(other) => Some(text_detail(&py_str(&other))),
        Err(_) => Some(text_detail(raw)),
    }
}

async fn list_audit(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelAuditRequest>,
) -> ApiResult<Json<PanelAuditResponse>> {
    let db = &state.app.db;
    let request = &payload;
    panel::run(&state, &caller, &payload.paged.auth, |_| async move {
        let ((rows, total), known) = tokio::try_join!(
            finance::audit_entries(
                db,
                request.paged.page,
                request.paged.limit,
                request.action.trim(),
                request.actor_id,
            ),
            finance::audit_actions(db),
        )?;
        Ok(PanelAuditResponse {
            entries: rows
                .into_iter()
                .map(|entry| PanelAuditRow {
                    id: entry.id,
                    actor_id: entry.actor_id,
                    actor_username: entry.actor_username,
                    action: entry.action,
                    target_type: entry.target_type,
                    target_id: entry.target_id,
                    detail: detail(entry.detail.as_deref()),
                    ip: entry.ip,
                    created_at: Some(entry.created_at),
                })
                .collect(),
            actions: known,
            meta: page_meta(total, request.paged.page, request.paged.limit),
            ..PanelAuditResponse::default()
        })
    })
    .await
    .map(Json)
}
