use axum::extract::State;
use pgb_domain::pyfmt::fmt_g;
use pgb_services::LogText;
use pgb_services::panels::free_trial::{self, TrialError};
use pgb_services::payments::support::log_type;
use pgb_services::webapp::panel_settings::{panel_test_duration_days, panel_test_volume_gb};

use super::auth::{Outcome, Rejection, authenticate_request, reply};
use super::services::expire_timestamp;
use crate::auth::webapp::GENERIC_ERROR;
use crate::extract::{Body, Caller};
use crate::models::webapp::common::WebAppAuthRequest;
use crate::models::webapp::trial::{
    WebAppTrialClaimRequest, WebAppTrialClaimResponse, WebAppTrialOffer, WebAppTrialOptionsResponse,
    WebAppTrialService,
};
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/webapp/trial/options", trial_options)
        .post("/webapp/trial/claim", claim_trial)
}

async fn trial_options(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppAuthRequest>,
) -> Json<WebAppTrialOptionsResponse> {
    let outcome: Outcome<WebAppTrialOptionsResponse> = async {
        let user_id = authenticate_request(&state, &caller, &request).await?;
        let options = free_trial::options(state.ctx(), user_id).await?;
        Ok(WebAppTrialOptionsResponse {
            ok: true,
            error: None,
            reason: options.reason.as_str().to_string(),
            offers: options
                .panels
                .iter()
                .map(|panel| WebAppTrialOffer {
                    panel_code: panel.code,
                    name: panel.name.clone(),
                    gb: panel_test_volume_gb(panel),
                    days: panel_test_duration_days(panel),
                })
                .collect(),
        })
    }
    .await;
    reply(outcome, "Webapp trial_options", GENERIC_ERROR)
}

async fn claim_trial(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppTrialClaimRequest>,
) -> Json<WebAppTrialClaimResponse> {
    let outcome: Outcome<WebAppTrialClaimResponse> = async {
        let user_id = authenticate_request(&state, &caller, &request.auth).await?;
        let account = free_trial::claim(state.ctx(), user_id, request.panel_code)
            .await
            .map_err(|err| match err {
                TrialError::Refused(message) => Rejection::user(message),
                TrialError::Failed(err) => err.into(),
            })?;
        let (code, gb, days) = (account.code, fmt_g(account.volume_gb), account.duration_days);
        state
            .ctx()
            .enqueue_log_markdown(
                log_type::OTHER,
                LogText::t(
                    "admin_logs.webapp_trial",
                    &[
                        ("user_id", &user_id),
                        ("code", &code),
                        ("volume", &gb),
                        ("days", &days),
                    ],
                ),
            )
            .await;
        Ok(WebAppTrialClaimResponse {
            ok: true,
            error: None,
            service_code: Some(code),
            service: Some(WebAppTrialService {
                code: code.to_string(),
                username: account.username,
                panel_name: account.panel.name,
                status: account.user.status.as_str().to_string(),
                used_traffic_bytes: account.user.used_traffic,
                total_traffic_bytes: account.user.data_limit.unwrap_or(0),
                expiration_timestamp: account.user.expire.as_ref().map(expire_timestamp),
                subscription_url: account.subscription_url,
                single_config_links: Vec::new(),
                is_test: true,
            }),
        })
    }
    .await;
    reply(outcome, "Webapp claim_trial", GENERIC_ERROR)
}
