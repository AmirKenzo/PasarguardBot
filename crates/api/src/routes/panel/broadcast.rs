use axum::extract::State;
use pgb_core::i18n::fa;
use pgb_domain::repo::broadcast as jobs;
use pgb_services::broadcast::manager;
use serde_json::{Map, Value, json};

use crate::auth::panel::{self, PanelActor};
use crate::extract::{Body, Caller};
use crate::models::panel::broadcast::{
    PanelBroadcastJobRequest, PanelBroadcastJobRow, PanelBroadcastResponse, PanelBroadcastSendRequest,
    TARGET_MODES,
};
use crate::models::panel::common::{ActionResponse, PanelRequest};
use crate::panel_ops::users::{audit_record, detail};
use crate::response::Failure;
use crate::routing::Router;
use crate::state::ApiState;
use crate::{ApiResult, Json};

const FINISHED_STATUSES: [&str; 3] = ["done", "canceled", "failed"];

pub fn router() -> Router {
    Router::new()
        .post("/panel/broadcast", broadcast_overview)
        .post("/panel/broadcast/send", broadcast_send)
        .post("/panel/broadcast/pause", broadcast_pause)
        .post("/panel/broadcast/resume", broadcast_resume)
        .post("/panel/broadcast/cancel", broadcast_cancel)
}

async fn log_action(state: &ApiState, actor: &PanelActor, action: &str, job_id: i64, extra: Option<Value>) {
    audit_record(
        state,
        actor,
        action,
        Some("broadcast"),
        Some(job_id.to_string()),
        extra,
    )
    .await;
}

fn payload_text(payload: &Value) -> String {
    match payload.get("text") {
        None | Some(Value::Null) => String::new(),
        Some(value) if !pgb_domain::db::json_truthy(value) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => crate::panel_ops::users::panel_settings::py_str(other),
    }
}

async fn broadcast_overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelBroadcastResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload, |_| async move {
        let rows = jobs::get_incomplete_jobs(&state.app.db).await;
        Ok(PanelBroadcastResponse {
            jobs: rows
                .into_iter()
                .map(|job| PanelBroadcastJobRow {
                    id: job.id,
                    text: payload_text(&job.payload_json),
                    can_pause: job.status == "running",
                    can_resume: job.status == "paused",
                    can_cancel: !FINISHED_STATUSES.contains(&job.status.as_str()),
                    target_mode: job.target_mode,
                    total_targets: job.total_targets,
                    sent_ok: job.sent_ok,
                    sent_fail: job.sent_fail,
                    status: Some(job.status),
                    created_at: Some(job.created_at),
                })
                .collect(),
            ..PanelBroadcastResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn broadcast_send(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelBroadcastSendRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor: PanelActor| async move {
        let text: String = payload.text.trim().chars().take(4000).collect();
        if text.is_empty() {
            return Ok(ActionResponse::failure(fa("api_broadcast.empty_text")));
        }
        let target_mode = if TARGET_MODES.contains(&payload.target_mode.as_str()) {
            payload.target_mode.as_str()
        } else {
            "all"
        };
        let mut body = Map::new();
        body.insert("text".into(), Value::String(text.clone()));
        let job_id = manager()
            .create_job(
                state,
                actor.user_id,
                target_mode,
                Value::Object(body),
                payload.delay_ms,
                payload.batch_size,
                payload.batch_delay_ms,
            )
            .await;
        let Some(job_id) = job_id.filter(|id| *id != 0) else {
            return Ok(ActionResponse::failure(fa("api_broadcast.not_created")));
        };
        jobs::update_job(&state.app.db, job_id, vec![("status", "queued".into())]).await;
        let (started, message) = manager().confirm_start(state, job_id).await;
        if !started {
            tracing::info!("panel: broadcast {job_id} queued but not started now: {message}");
        }
        log_action(
            state,
            &actor,
            "broadcast_create",
            job_id,
            detail(vec![
                ("target_mode", json!(target_mode)),
                ("length", json!(text.chars().count())),
            ]),
        )
        .await;
        Ok(ActionResponse {
            message: Some(fa("api_broadcast.queued").into()),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

#[derive(Clone, Copy)]
enum JobAction {
    Pause,
    Resume,
    Cancel,
}

async fn job_action(
    state: ApiState,
    caller: Caller,
    payload: PanelBroadcastJobRequest,
    kind: JobAction,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor: PanelActor| async move {
        let job_id = payload.job_id;
        let (ok, _) = match kind {
            JobAction::Pause => manager().pause_job(state, job_id).await,
            JobAction::Resume => manager().resume_job(state, job_id).await,
            JobAction::Cancel => manager().cancel_job(state, job_id).await,
        };
        let (action, refused, success) = match kind {
            JobAction::Pause => (
                "broadcast_pause",
                fa("api_broadcast.cannot_pause"),
                fa("api_broadcast.paused"),
            ),
            JobAction::Resume => (
                "broadcast_resume",
                fa("api_broadcast.cannot_resume"),
                fa("api_broadcast.resumed"),
            ),
            JobAction::Cancel => (
                "broadcast_cancel",
                fa("api_broadcast.cannot_cancel"),
                fa("api_broadcast.cancelled"),
            ),
        };
        log_action(state, &actor, action, job_id, None).await;
        if !ok {
            return Ok(ActionResponse::failure(refused));
        }
        Ok(ActionResponse {
            message: Some(success.into()),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn broadcast_pause(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelBroadcastJobRequest>,
) -> ApiResult<Json<ActionResponse>> {
    job_action(state, caller, payload, JobAction::Pause).await
}

async fn broadcast_resume(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelBroadcastJobRequest>,
) -> ApiResult<Json<ActionResponse>> {
    job_action(state, caller, payload, JobAction::Resume).await
}

async fn broadcast_cancel(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelBroadcastJobRequest>,
) -> ApiResult<Json<ActionResponse>> {
    job_action(state, caller, payload, JobAction::Cancel).await
}
