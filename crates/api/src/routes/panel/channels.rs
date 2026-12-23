use axum::extract::State;
use pgb_core::i18n::fa;
use pgb_domain::repo::{channels as channel_repo, log_channels};
use pgb_services::channel_gate::bump_channel_gate_generation;
use serde_json::json;

use crate::auth::panel::{self, PanelActor};
use crate::extract::{Body, Caller};
use crate::models::panel::channels::{
    DESTINATION_TYPES, PanelChannelCreateRequest, PanelChannelDeleteRequest, PanelChannelRow,
    PanelChannelsResponse, PanelLogChannelDeleteRequest, PanelLogChannelRow, PanelLogChannelSaveRequest,
};
use crate::models::panel::common::{ActionResponse, PanelRequest};
use crate::panel_ops::users::{audit_record, detail};
use crate::response::Failure;
use crate::routing::Router;
use crate::state::ApiState;
use crate::{ApiResult, Json};

const LOG_TYPES: [&str; 9] = [
    "manual_card",
    "auto_card",
    "crypto",
    "reseller",
    "referral",
    "other",
    "backup",
    "app_files",
    "purchase",
];

pub fn router() -> Router {
    Router::new()
        .post("/panel/channels", channels_overview)
        .post("/panel/channels/create", channel_create)
        .post("/panel/channels/delete", channel_delete)
        .post("/panel/channels/logs/save", log_channel_save)
        .post("/panel/channels/logs/delete", log_channel_delete)
}

fn done(message: &str) -> ActionResponse {
    ActionResponse {
        message: Some(message.to_string()),
        ..ActionResponse::default()
    }
}

async fn channels_overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelChannelsResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload, |_| async move {
        let db = &state.app.db;
        let (channels, logs) = tokio::try_join!(
            channel_repo::get_all_channels(db),
            log_channels::get_all_log_channels(db),
        )?;
        Ok(PanelChannelsResponse {
            channels: channels
                .into_iter()
                .map(|channel| PanelChannelRow {
                    id: channel.id,
                    title: Some(channel.title),
                    link: Some(channel.link),
                })
                .collect(),
            log_channels: logs
                .into_iter()
                .map(|item| PanelLogChannelRow {
                    id: item.id,
                    log_type: item.log_type,
                    chat_id: Some(item.chat_id),
                    topic_id: item.topic_id,
                    destination_type: item.destination_type,
                    is_active: item.is_active,
                })
                .collect(),
            log_types: LOG_TYPES.iter().map(|kind| kind.to_string()).collect(),
            ..PanelChannelsResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn channel_create(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelChannelCreateRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor: PanelActor| async move {
        let title: String = payload.title.trim().chars().take(100).collect();
        let link: String = payload.link.trim().chars().take(100).collect();
        if title.is_empty() || link.is_empty() {
            return Ok(ActionResponse::failure(fa(
                "api_channels.title_and_link_required",
            )));
        }
        let ok = channel_repo::add_or_update_channel(&state.app.db, payload.channel_id, &link, &title).await;
        if ok {
            bump_channel_gate_generation(state.ctx()).await;
        }
        audit_record(
            state,
            &actor,
            "channel_create",
            Some("channel"),
            Some(payload.channel_id.to_string()),
            None,
        )
        .await;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_channels.not_saved")));
        }
        Ok(done(fa("api_channels.saved")))
    })
    .await?;
    Ok(Json(result))
}

async fn channel_delete(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelChannelDeleteRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor: PanelActor| async move {
        let ok = channel_repo::delete_channel(&state.app.db, payload.channel_id).await;
        if ok {
            bump_channel_gate_generation(state.ctx()).await;
        }
        audit_record(
            state,
            &actor,
            "channel_delete",
            Some("channel"),
            Some(payload.channel_id.to_string()),
            None,
        )
        .await;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_channels.not_found")));
        }
        Ok(done(fa("api_channels.deleted")))
    })
    .await?;
    Ok(Json(result))
}

async fn log_channel_save(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelLogChannelSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor: PanelActor| async move {
        if !LOG_TYPES.contains(&payload.log_type.as_str()) {
            return Ok(ActionResponse::failure(fa("api_channels.bad_log_type")));
        }
        let destination = if DESTINATION_TYPES.contains(&payload.destination_type.as_str()) {
            payload.destination_type.as_str()
        } else {
            "channel"
        };
        log_channels::create_or_update_log_channel(
            &state.app.db,
            &payload.log_type,
            destination,
            payload.chat_id,
            payload.topic_id,
            None,
            true,
        )
        .await?;
        audit_record(
            state,
            &actor,
            "log_channel_set",
            Some("log_channel"),
            Some(payload.log_type.clone()),
            detail(vec![
                ("chat_id", json!(payload.chat_id)),
                ("topic_id", json!(payload.topic_id)),
            ]),
        )
        .await;
        Ok(done(fa("api_channels.log_target_saved")))
    })
    .await?;
    Ok(Json(result))
}

async fn log_channel_delete(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelLogChannelDeleteRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor: PanelActor| async move {
        let ok = log_channels::delete_log_channel(&state.app.db, payload.log_id).await?;
        audit_record(
            state,
            &actor,
            "log_channel_delete",
            Some("log_channel"),
            Some(payload.log_id.to_string()),
            None,
        )
        .await;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_channels.log_target_not_found")));
        }
        Ok(done(fa("api_channels.log_target_deleted")))
    })
    .await?;
    Ok(Json(result))
}
