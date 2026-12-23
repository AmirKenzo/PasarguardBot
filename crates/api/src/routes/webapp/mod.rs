pub mod auth;
pub mod balance;
pub mod bot_reseller;
pub mod buy;
pub mod ir_gateways;
pub mod pwa;
pub mod renew;
pub mod reseller;
pub mod services;
pub mod tonpays;
pub mod transactions;
pub mod trial;
pub mod upgrade;
pub mod usage_chart;
pub mod wallet_history;

use axum::extract::State;
use axum::http::{HeaderMap, Method};
use axum::response::{IntoResponse, Response};

pub use crate::auth::webapp::{GENERIC_ERROR, SESSION_INVALID};
use crate::extract::PathParams;
use crate::files::{FileResponse, IMMUTABLE, file_inside};
use crate::mime::guess_type;
use crate::response::Reply;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .include(auth::router())
        .include(services::router())
        .include(usage_chart::router())
        .include(renew::router())
        .include(buy::router())
        .include(balance::router())
        .include(tonpays::router())
        .include(ir_gateways::router())
        .include(transactions::router())
        .include(trial::router())
        .include(wallet_history::router())
        .include(upgrade::router())
        .include(reseller::router())
        .include(bot_reseller::router())
        .include(pwa::router())
        // Catch-all SPA fallback: must stay after every real route above.
        .get("/webapp", serve_webapp)
        .get("/webapp/{full_path:path}", serve_webapp)
}

const NO_CACHE: &str = "no-cache, no-store, must-revalidate";

pub async fn serve_webapp(
    State(state): State<ApiState>,
    params: PathParams,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let full_path = params.get("full_path").unwrap_or("");
    let dist = state.frontend_dist();
    if !full_path.is_empty() {
        if let Some(candidate) = file_inside(dist, full_path).await {
            let name = candidate
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let media_type = guess_type(&name).unwrap_or_else(|| "application/octet-stream".into());
            let cache = if full_path.starts_with("assets/") {
                IMMUTABLE
            } else {
                NO_CACHE
            };
            return FileResponse::new(candidate)
                .media_type(&media_type)
                .header("cache-control", cache)
                .precompressed(&headers)
                .await
                .respond(&headers, &method)
                .await;
        }
        if full_path.starts_with("assets/") {
            // A chunk of an older build: a real 404 makes the client reload.
            return Reply::empty()
                .status(404)
                .header("cache-control", NO_CACHE)
                .into_response();
        }
    }
    FileResponse::new(dist.join("index.html"))
        .media_type("text/html; charset=utf-8")
        .header("cache-control", NO_CACHE)
        .precompressed(&headers)
        .await
        .respond(&headers, &method)
        .await
}
