use axum::extract::State;
use pgb_core::i18n::fa;
use pgb_core::time::now_secs;

use crate::auth::panel;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, page_meta};
use crate::models::panel::services::{
    PanelPanelOption, PanelServiceDeleteRequest, PanelServiceRow, PanelServiceToggleRequest,
    PanelServicesRequest, PanelServicesResponse,
};
use crate::panel_ops::users::queries;
use crate::panel_ops::users::service_admin;
use crate::response::Failure;
use crate::routing::Router;
use crate::state::ApiState;
use crate::{ApiResult, Json};

pub fn router() -> Router {
    Router::new()
        .post("/panel/services", list_services)
        .post("/panel/services/toggle", toggle_service)
        .post("/panel/services/delete", delete_service)
}

async fn list_services(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelServicesRequest>,
) -> ApiResult<Json<PanelServicesResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        let ((rows, total), panels) = tokio::try_join!(
            queries::list_services(
                state,
                payload.q.trim(),
                &payload.panel,
                &payload.state,
                payload.page,
                payload.limit,
            ),
            queries::panel_names(state),
        )?;
        let now = now_secs();
        Ok(PanelServicesResponse {
            services: rows
                .iter()
                .map(|service| PanelServiceRow {
                    code: service.code,
                    user_id: service.id,
                    username: Some(service.username.clone()),
                    panel: queries::panel_name(&panels, service.in_panel.unwrap_or(0)),
                    panel_code: service.in_panel,
                    package_size: service.package_size.map(|size| size as f64),
                    expiration_time: service.expiration_time,
                    enable: service.enable,
                    expired: service
                        .expiration_time
                        .is_some_and(|expire| expire != 0 && expire <= now),
                    is_test: service.is_test.unwrap_or(false),
                })
                .collect(),
            panels: panels
                .into_iter()
                .map(|(code, name)| PanelPanelOption { code, name })
                .collect(),
            meta: page_meta(total, payload.page, payload.limit),
            ..PanelServicesResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

fn action(message: &str) -> ActionResponse {
    ActionResponse {
        message: Some(message.to_string()),
        ..ActionResponse::default()
    }
}

async fn toggle_service(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelServiceToggleRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor| async move {
        if !service_admin::set_enabled(state, &actor, payload.code, payload.enabled).await? {
            return Ok(ActionResponse::failure(fa("api_services.not_found")));
        }
        Ok(action(if payload.enabled {
            fa("api_services.enabled")
        } else {
            fa("api_services.disabled")
        }))
    })
    .await?;
    Ok(Json(result))
}

async fn delete_service(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelServiceDeleteRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor| async move {
        if !service_admin::delete(state, &actor, payload.code).await? {
            return Ok(ActionResponse::failure(fa("api_services.not_found")));
        }
        Ok(action(fa("api_services.deleted")))
    })
    .await?;
    Ok(Json(result))
}
