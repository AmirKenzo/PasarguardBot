use pgb_core::i18n::fa;
use std::sync::Arc;

use axum::extract::State;
use pgb_services::theme::json::dumps_pretty;
use pgb_services::theme::webapp::{self, MAX_LIBRARY_THEMES, ThemeError, WebappThemeError, error_text};
use pgb_telegram::ParseMode;
use pgb_telegram::client::{FileMessage, FileSource};
use serde_json::{Value, json};

use crate::auth::panel;
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, PanelRequest};
use crate::models::panel::webapp_theme::{
    WebappThemeActivateRequest, WebappThemeIdRequest, WebappThemeOptionsRequest, WebappThemeOverviewResponse,
    WebappThemeSaveRequest, WebappThemeSaveResponse, WebappThemeShareResponse,
};
use crate::panel_ops::content::audit;
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/panel/webapp-themes", overview)
        .post("/panel/webapp-themes/save", save_theme)
        .post("/panel/webapp-themes/delete", delete_theme)
        .post("/panel/webapp-themes/activate", activate)
        .post("/panel/webapp-themes/options", update_options)
        .post("/panel/webapp-themes/share", share)
        .post("/panel/webapp-themes/send", send)
}

fn done(message: &str) -> ActionResponse {
    ActionResponse {
        message: Some(message.to_string()),
        ..ActionResponse::default()
    }
}

fn theme_failure(err: WebappThemeError) -> anyhow::Result<&'static str> {
    match err {
        WebappThemeError::Theme(ThemeError(code)) => Ok(error_text(code)),
        WebappThemeError::Db(err) => Err(err.into()),
    }
}

async fn overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<WebappThemeOverviewResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, payload, |_| async {
        let config = webapp::get_config(state).await;
        Ok(WebappThemeOverviewResponse {
            mode: config.mode,
            active: config.active,
            user_scheme: config.user_scheme,
            user_pick: config.user_pick,
            themes: webapp::list_themes(state).await?,
            max_themes: MAX_LIBRARY_THEMES,
            ..WebappThemeOverviewResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn save_theme(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<WebappThemeSaveRequest>,
) -> ApiResult<Json<WebappThemeSaveResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let saved = webapp::save_theme(
            state,
            &Value::Object(payload.theme.clone()),
            &payload.name,
            payload.theme_id,
            Some(actor.user_id),
            &payload.source_bot,
            payload.imported,
        )
        .await;
        let theme_id = match saved {
            Ok(theme_id) => theme_id,
            Err(err) => return Ok(WebappThemeSaveResponse::failure(theme_failure(err)?)),
        };
        let action = if payload.theme_id.is_some_and(|id| id != 0) {
            "webapp_theme_update"
        } else {
            "webapp_theme_create"
        };
        audit(
            state,
            &actor,
            action,
            Some("webapp_theme"),
            Some(theme_id.to_string()),
            Some(json!({ "imported": payload.imported })),
        )
        .await;
        Ok(WebappThemeSaveResponse {
            message: Some(fa("api_webapp_themes.saved").into()),
            theme_id: Some(theme_id),
            ..WebappThemeSaveResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn delete_theme(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<WebappThemeIdRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        if !webapp::delete_theme(state, payload.theme_id).await? {
            return Ok(ActionResponse::failure(error_text("not_found")));
        }
        audit(
            state,
            &actor,
            "webapp_theme_delete",
            Some("webapp_theme"),
            Some(payload.theme_id.to_string()),
            None,
        )
        .await;
        Ok(done(fa("api_webapp_themes.deleted")))
    })
    .await?;
    Ok(Json(response))
}

async fn activate(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<WebappThemeActivateRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let snapshot = payload.theme.clone().map(Value::Object);
        if let Err(err) = webapp::activate(state, &payload.active, snapshot.as_ref()).await {
            return Ok(ActionResponse::failure(theme_failure(err)?));
        }
        audit(
            state,
            &actor,
            "webapp_theme_activate",
            Some("webapp_theme"),
            None,
            Some(json!({ "active": payload.active })),
        )
        .await;
        Ok(done(fa("api_webapp_themes.activated")))
    })
    .await?;
    Ok(Json(response))
}

async fn update_options(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<WebappThemeOptionsRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        if let Err(ThemeError(code)) = webapp::update_options(
            state,
            payload.mode.as_deref(),
            payload.user_scheme,
            payload.user_pick,
        )
        .await
        {
            return Ok(ActionResponse::failure(error_text(code)));
        }
        let detail = json!({
            "mode": payload.mode,
            "user_scheme": payload.user_scheme,
            "user_pick": payload.user_pick,
        });
        audit(
            state,
            &actor,
            "webapp_theme_options",
            Some("settings"),
            None,
            Some(detail),
        )
        .await;
        Ok(done(fa("api_webapp_themes.settings_saved")))
    })
    .await?;
    Ok(Json(response))
}

async fn share(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<WebappThemeIdRequest>,
) -> ApiResult<Json<WebappThemeShareResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |_| async {
        let Some(entry) = webapp::get_theme(state, payload.theme_id).await? else {
            return Ok(WebappThemeShareResponse::failure(error_text("not_found")));
        };
        let data = match webapp::share_pack(&entry) {
            Value::Object(map) => map,
            _ => Default::default(),
        };
        Ok(WebappThemeShareResponse {
            data,
            file_name: webapp::share_file_name(&entry.name),
            ..WebappThemeShareResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn send(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<WebappThemeIdRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let Some(entry) = webapp::get_theme(state, payload.theme_id).await? else {
            return Ok(ActionResponse::failure(error_text("not_found")));
        };
        let body = dumps_pretty(&webapp::share_pack(&entry));
        let mut message = FileMessage::new(
            FileSource::Bytes {
                name: Some(webapp::share_file_name(&entry.name)),
                data: Arc::new(body.into_bytes()),
            },
            webapp::share_caption(&entry),
            ParseMode::CustomMarkdown,
        );
        message.force_document = true;
        if let Err(err) = state.tg.send_file(actor.user_id, &message).await {
            tracing::error!("panel: webapp theme delivery failed: {err}");
            return Ok(ActionResponse::failure(fa("api_webapp_themes.file_not_sent")));
        }
        audit(
            state,
            &actor,
            "webapp_theme_send",
            Some("webapp_theme"),
            Some(payload.theme_id.to_string()),
            None,
        )
        .await;
        Ok(done(fa("api_webapp_themes.file_sent")))
    })
    .await?;
    Ok(Json(response))
}
