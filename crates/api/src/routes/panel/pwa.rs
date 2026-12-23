use axum::extract::State;
use pgb_core::i18n::fa;
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::settings;
use pgb_services::theme::pwa_icons::{MAX_UPLOAD_BYTES, has_custom_icon, save_icon};
use pgb_services::theme::write_settings;
use serde_json::{Value, json};

use crate::auth::panel;
use crate::error::ApiResult;
use crate::extract::{Body, Caller, Form};
use crate::models::panel::common::{ActionResponse, PanelRequest};
use crate::models::panel::pwa::{
    PwaIconUploadForm, PwaIconUploadResponse, PwaSettingsResponse, PwaSettingsSaveRequest,
};
use crate::panel_ops::content::audit;
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/panel/pwa", read_pwa_settings)
        .post("/panel/pwa/save", save_pwa_settings)
        .post("/panel/pwa/icon", upload_pwa_icon)
}

fn text_setting(setting: Option<&pgb_domain::models::Settings>, key: &str) -> String {
    match setting.and_then(|s| s.get(key)) {
        Some(Value::String(text)) => text,
        Some(Value::Null) | None => String::new(),
        Some(other) if !pgb_domain::db::json_truthy(&other) => String::new(),
        Some(other) => other.to_string(),
    }
}

async fn icon_version(state: &ApiState) -> Option<i64> {
    settings::get_settings(&state.app.db)
        .await
        .map(|s| s.get_i64("pwa_icon_updated_at").unwrap_or(0))
}

async fn read_pwa_settings(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PwaSettingsResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, payload, |_| async {
        let setting = settings::get_settings(&state.app.db).await;
        let setting = setting.as_deref();
        Ok(PwaSettingsResponse {
            app_name: text_setting(setting, "pwa_app_name"),
            short_name: text_setting(setting, "pwa_short_name"),
            description: text_setting(setting, "pwa_description"),
            has_custom_icon: has_custom_icon(&state.app.config.project_root),
            icon_version: icon_version(state).await.unwrap_or(0),
            ..PwaSettingsResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn save_pwa_settings(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PwaSettingsSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let or_default = |value: &str, default: &str| {
            let value = py_strip(value);
            if value.is_empty() {
                default.to_string()
            } else {
                value.to_string()
            }
        };
        let updates = [
            (
                "pwa_app_name",
                json!(or_default(&payload.app_name, "PasarguardBot WebApp")),
            ),
            (
                "pwa_short_name",
                json!(or_default(&payload.short_name, "PasarguardBot")),
            ),
            ("pwa_description", json!(py_strip(&payload.description))),
        ];
        write_settings(state, &updates).await;
        audit(
            state,
            &actor,
            "pwa_settings_update",
            Some("settings"),
            None,
            Some(json!({ "keys": ["pwa_app_name", "pwa_description", "pwa_short_name"] })),
        )
        .await;
        Ok(ActionResponse {
            message: Some(fa("api_pwa.settings_saved").into()),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn upload_pwa_icon(
    State(state): State<ApiState>,
    caller: Caller,
    Form(form): Form<PwaIconUploadForm>,
) -> ApiResult<Json<PwaIconUploadResponse>> {
    let state = &state;
    let credentials = PanelRequest {
        session_token: form.session_token.clone(),
        init_data: form.init_data.clone(),
    };
    let response = panel::run(state, &caller, &credentials, |actor| async move {
        let file = form.file;
        if !file.content_type.as_deref().unwrap_or("").starts_with("image/") {
            return Ok(PwaIconUploadResponse::failure(fa("api_pwa.not_an_image")));
        }
        if file.size() > MAX_UPLOAD_BYTES {
            return Ok(PwaIconUploadResponse::failure(fa("api_pwa.image_too_big")));
        }
        let root = state.app.config.project_root.clone();
        let data = file.data.clone();
        let saved = tokio::task::spawn_blocking(move || save_icon(&root, &data)).await;
        if !matches!(saved, Ok(Ok(()))) {
            return Ok(PwaIconUploadResponse::failure(fa("api_pwa.bad_image")));
        }
        let version = icon_version(state).await.map_or(1, |current| current + 1);
        write_settings(state, &[("pwa_icon_updated_at", json!(version))]).await;
        audit(
            state,
            &actor,
            "pwa_icon_update",
            Some("settings"),
            None,
            Some(json!({ "icon_version": version })),
        )
        .await;
        Ok(PwaIconUploadResponse {
            message: Some(fa("api_pwa.icon_updated").into()),
            icon_version: version,
            ..PwaIconUploadResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}
