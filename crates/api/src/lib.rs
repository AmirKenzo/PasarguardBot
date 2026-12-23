extern crate self as pgb_api;

pub mod auth;
pub mod error;
pub mod extract;
pub mod files;
pub mod json;
pub mod mime;
pub mod models;
pub mod panel_ops;
pub mod response;
pub mod routes;
pub mod routing;
pub mod state;
pub mod validate;

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::Context;
use axum_server::Handle;
use axum_server::tls_rustls::RustlsConfig;
use pgb_core::telemetry::Shutdown;
use pgb_services::Ctx;

pub use error::{ApiError, ApiResult, HttpError};
pub use extract::{Body, Caller, Form, Path, UploadFile};
pub use response::{Failure, Json, Reply};
pub use routing::Router;
pub use state::ApiState;
pub use validate::Validate;

pub use pgb_api_macros::Model;

pub async fn serve(ctx: Ctx, shutdown: Shutdown) -> anyhow::Result<()> {
    let Some(port) = ctx.app.config.fastapi_port else {
        tracing::info!("[API] disabled (FASTAPI_PORT not configured)");
        return Ok(());
    };
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let tls = tls_config(&ctx).await?;
    let state = ApiState::new(ctx);
    let app = routes::app(state);

    let handle = Handle::new();
    let stopper = handle.clone();
    tokio::spawn(async move {
        shutdown.cancelled().await;
        stopper.graceful_shutdown(Some(Duration::from_secs(5)));
    });

    let service = app.into_make_service_with_connect_info::<SocketAddr>();
    match tls {
        Some(tls) => {
            tracing::info!("[API] listening on https://{addr}");
            axum_server::bind_rustls(addr, tls)
                .handle(handle)
                .serve(service)
                .await?;
        }
        None => {
            tracing::info!("[API] listening on http://{addr}");
            axum_server::bind(addr).handle(handle).serve(service).await?;
        }
    }
    Ok(())
}

async fn tls_config(ctx: &Ctx) -> anyhow::Result<Option<RustlsConfig>> {
    let config = &ctx.app.config;
    let (cert, key) = (&config.ssl_certfile, &config.ssl_keyfile);
    if cert.is_empty() || key.is_empty() {
        return Ok(None);
    }
    let config = RustlsConfig::from_pem_file(cert, key)
        .await
        .context("cannot load SSL_CERTFILE / SSL_KEYFILE")?;
    Ok(Some(config))
}
