use axum::extract::State;
use axum::http::{HeaderMap, Method};
use axum::response::{IntoResponse, Response};
use pgb_domain::repo::settings as settings_repo;
use pgb_services::payments::support::{py_str, truthy};
use pgb_services::theme::pwa_icons::resolve_icon_path;
use pgb_services::theme::webapp::public_config;
use serde_json::json;

use crate::error::{ApiError, ApiResult};
use crate::extract::PathParams;
use crate::files::FileResponse;
use crate::response::Reply;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .get("/webapp/manifest.webmanifest", webapp_manifest)
        .get("/webapp/icons/{filename}", webapp_icon)
        .get("/webapp/theme", webapp_theme_config)
}

const THEME_COLOR: &str = "#2563eb";
const BACKGROUND_COLOR: &str = "#f4f5f9";

fn webapp_scope(webapp_url: &str) -> String {
    let path = webapp_url
        .split_once("://")
        .map_or(webapp_url, |(_, rest)| {
            rest.find('/').map_or("", |index| &rest[index..])
        })
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    let path = if path.is_empty() { "/webapp" } else { path };
    if path.ends_with('/') {
        path.to_string()
    } else {
        format!("{path}/")
    }
}

async fn webapp_manifest(State(state): State<ApiState>) -> Response {
    let settings = settings_repo::get_settings(&state.app.db).await;
    let text = |key: &str, default: &str| match settings.as_ref().and_then(|s| s.get(key)) {
        Some(value) if truthy(&value) => py_str(&value),
        _ => default.to_string(),
    };
    let version = settings
        .as_ref()
        .and_then(|s| s.get_i64("pwa_icon_updated_at"))
        .unwrap_or(0);
    let scope = webapp_scope(&state.app.config.webapp_url);
    let icon = |src: &str, sizes: &str, purpose: &str| {
        json!({
            "src": format!("icons/{src}?v={version}"),
            "sizes": sizes,
            "type": "image/png",
            "purpose": purpose,
        })
    };
    let manifest = json!({
        "id": scope,
        "name": text("pwa_app_name", "PasarguardBot WebApp"),
        "short_name": text("pwa_short_name", "PasarguardBot"),
        "description": text("pwa_description", ""),
        "start_url": scope,
        "scope": scope,
        "display": "standalone",
        "background_color": BACKGROUND_COLOR,
        "theme_color": THEME_COLOR,
        "lang": "fa",
        "dir": "rtl",
        "icons": [
            icon("icon-192.png", "192x192", "any"),
            icon("icon-512.png", "512x512", "any"),
            icon("icon-maskable-192.png", "192x192", "maskable"),
            icon("icon-maskable-512.png", "512x512", "maskable"),
        ],
    });
    Reply::json(&manifest)
        .media_type("application/manifest+json")
        .into_response()
}

async fn webapp_icon(
    State(state): State<ApiState>,
    params: PathParams,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let filename = params.get("filename").unwrap_or("");
    let Some(path) = resolve_icon_path(&state.app.config.project_root, filename) else {
        return Reply::empty().status(404).into_response();
    };
    // Icons are versioned by the manifest's `?v=`, so a long max-age is safe.
    FileResponse::new(path)
        .media_type("image/png")
        .header("cache-control", "public, max-age=31536000")
        .respond(&headers, &method)
        .await
}

async fn webapp_theme_config(State(state): State<ApiState>) -> ApiResult<Reply> {
    let config = public_config(state.ctx()).await.map_err(ApiError::from)?;
    Ok(Reply::json(&config).header("cache-control", "no-cache"))
}
