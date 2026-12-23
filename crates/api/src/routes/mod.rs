pub mod panel;
pub mod sms;
pub mod webapp;
pub mod webhook;

use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderValue, header};
use axum::middleware::{from_fn, map_response};
use axum::response::Response;

use crate::auth::webapp::header_auth_middleware;
use crate::error::HttpError;
use crate::extract::DEFAULT_BODY_LIMIT;
use crate::files::StaticFiles;
use crate::routing::{Router, dispatch};
use crate::state::ApiState;

pub fn app(state: ApiState) -> axum::Router {
    let mut routes = Router::new();
    if state.app.config.api_docs_enabled {
        routes = routes
            .get("/openapi.json", not_found)
            .get("/docs", not_found)
            .get("/docs/oauth2-redirect", not_found)
            .get("/redoc", not_found);
    }
    routes = routes
        .include_at("/api", sms::router())
        .include_at("/api", webhook::router())
        .include_at("/api", webapp::router())
        .include_at("/api", panel::router());

    let assets = state.frontend_dist().join("assets");
    if assets.exists() {
        // `/api/webapp/assets` serves proxies that only forward `/api/*`.
        routes = routes
            .mount("/webapp/assets", StaticFiles::new(&assets))
            .mount("/api/webapp/assets", StaticFiles::new(&assets));
    }

    // The SPA at the bare domain root, registered last so it never shadows a real route.
    routes = routes
        .get("/", webapp::serve_webapp)
        .get("/{full_path:path}", webapp::serve_webapp);

    let table = Arc::new(routes.compile(&state));
    axum::Router::new()
        .fallback(dispatch)
        .with_state(table)
        .layer(from_fn(header_auth_middleware))
        .layer(DefaultBodyLimit::max(DEFAULT_BODY_LIMIT))
        .layer(map_response(server_header))
}

async fn server_header(mut response: Response) -> Response {
    response
        .headers_mut()
        .entry(header::SERVER)
        .or_insert(HeaderValue::from_static("uvicorn"));
    response
}

async fn not_found() -> HttpError {
    HttpError::status(404)
}
