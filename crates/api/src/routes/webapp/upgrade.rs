use axum::extract::State;
use pgb_core::i18n::{fa, fa_with};
use pgb_domain::format::conversions::gigabytes_to_bytes;
use pgb_domain::models::{Panels, Service};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{services, user as user_repo};
use pgb_panel::models::UserModify;
use pgb_services::LogText;
use pgb_services::billing::panel_tools::panel_client;
use pgb_services::billing::upgrade::{Upgrade, add_volume, extend_time};
use pgb_services::payments::support::{log_followup_failure, log_type, send_text};
use pgb_services::webapp::panel_settings::{
    get_panel_time_plan, get_panel_volume_plan, panel_time_plans, panel_volume_plans,
};
use pgb_services::webapp::user_error;
use pgb_telegram::ParseMode;

use super::auth::{Outcome, Rejection, authenticate, reply};
use super::services::{
    GENERIC_ERROR, ensure_service_action, is_fair_usage_service, is_test, resolve_owned_service,
};
use crate::extract::{Body, Caller};
use crate::models::webapp::upgrade::{
    TimePlanItem, VolumePlanItem, WebAppExtendTimeConfirmRequest, WebAppExtendTimeConfirmResponse,
    WebAppExtendTimeOptionsRequest, WebAppExtendTimeOptionsResponse, WebAppExtraVolumeConfirmRequest,
    WebAppExtraVolumeConfirmResponse, WebAppExtraVolumeOptionsRequest, WebAppExtraVolumeOptionsResponse,
    WebAppTransferConfigRequest, WebAppTransferConfigResponse,
};
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/webapp/services/extend-time/options", get_extend_time_options)
        .post("/webapp/services/extend-time/confirm", confirm_extend_time)
        .post("/webapp/services/extra-volume/options", get_extra_volume_options)
        .post("/webapp/services/extra-volume/confirm", confirm_extra_volume)
        .post("/webapp/services/transfer", transfer_config)
}

async fn upgradable_service(
    state: &ApiState,
    caller: &Caller,
    code: i64,
    init_data: Option<&str>,
    session_token: Option<&str>,
    test_error: &str,
    action: &str,
) -> Outcome<(i64, Service, Panels)> {
    let user_id = authenticate(state, caller, init_data, session_token).await?;
    let (service, panel) = resolve_owned_service(state, code, user_id).await?;
    ensure_service_action(state, &service, &panel, action).await?;
    if is_test(&service) {
        return Err(Rejection::user(test_error));
    }
    Ok((user_id, service, panel))
}

fn required_panel_userid(service: &Service) -> anyhow::Result<i64> {
    service
        .panel_userid
        .ok_or_else(|| user_error(fa("api_services.panel_user_id_missing")))
}

async fn get_extend_time_options(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppExtendTimeOptionsRequest>,
) -> Json<WebAppExtendTimeOptionsResponse> {
    let outcome = async {
        let (_, _, panel) = upgradable_service(
            &state,
            &caller,
            request.code,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
            fa("api_services.test_not_renewable"),
            "extend_time",
        )
        .await?;
        let plans = panel_time_plans(&panel);
        if plans.is_empty() {
            return Err(Rejection::user(fa("api_services.no_time_plan")));
        }
        Ok(WebAppExtendTimeOptionsResponse {
            ok: true,
            service_code: Some(request.code.to_string()),
            panel_name: Some(panel.name.clone()),
            plans: plans
                .into_iter()
                .map(|plan| TimePlanItem {
                    id: plan.id,
                    duration_days: plan.duration_days,
                    price: plan.price,
                })
                .collect(),
            error: None,
        })
    }
    .await;
    reply(outcome, "Webapp get_extend_time_options", GENERIC_ERROR)
}

async fn confirm_extend_time(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppExtendTimeConfirmRequest>,
) -> Json<WebAppExtendTimeConfirmResponse> {
    let outcome = async {
        let (user_id, service, panel) = upgradable_service(
            &state,
            &caller,
            request.code,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
            fa("api_services.test_not_renewable"),
            "extend_time",
        )
        .await?;
        let plan = get_panel_time_plan(&panel, request.plan_id)
            .ok_or_else(|| Rejection::user(fa("api_services.bad_time_plan")))?;
        let (price, added_days) = (plan.price, plan.duration_days);

        required_panel_userid(&service)?;
        let upgrade = Upgrade {
            user_id,
            service: &service,
            panel: &panel,
            price,
        };
        let (new_timestamp, new_balance) = extend_time(state.ctx(), upgrade, added_days)
            .await?
            .ok_or_else(|| Rejection::user(fa("api_services.low_balance")))?;

        let log = LogText::t(
            "admin_logs.webapp_time_added",
            &[
                ("user_id", &user_id),
                ("code", &request.code),
                ("name", &service.username),
                ("days", &added_days),
                ("price", &fmt_int_commas(price)),
                ("balance", &fmt_int_commas(new_balance)),
            ],
        );
        state.enqueue_log_markdown(log_type::OTHER, log).await;
        Ok(WebAppExtendTimeConfirmResponse {
            ok: true,
            new_balance: Some(new_balance),
            new_expiration_timestamp: Some(new_timestamp),
            added_days: Some(added_days),
            amount_paid: Some(price),
            config_name: Some(service.username.clone()),
            error: None,
        })
    }
    .await;
    let context = format!("extend-time confirm for service={}", request.code);
    reply(outcome, &context, fa("api_services.add_time_failed"))
}

async fn get_extra_volume_options(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppExtraVolumeOptionsRequest>,
) -> Json<WebAppExtraVolumeOptionsResponse> {
    let outcome = async {
        let (_, service, panel) = upgradable_service(
            &state,
            &caller,
            request.code,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
            fa("api_services.test_not_upgradable"),
            "extra_volume",
        )
        .await?;
        if is_fair_usage_service(&state, &service, panel.code).await {
            return Err(Rejection::user(fa("api_services.fair_usage_no_extra")));
        }
        let plans = panel_volume_plans(&panel);
        if plans.is_empty() {
            return Err(Rejection::user(fa("api_services.no_volume_plan")));
        }
        Ok(WebAppExtraVolumeOptionsResponse {
            ok: true,
            service_code: Some(request.code.to_string()),
            panel_name: Some(panel.name.clone()),
            plans: plans
                .into_iter()
                .map(|plan| VolumePlanItem {
                    id: plan.id,
                    storage_gb: plan.storage_gb.as_f64(),
                    price: plan.price,
                })
                .collect(),
            error: None,
        })
    }
    .await;
    reply(outcome, "Webapp get_extra_volume_options", GENERIC_ERROR)
}

async fn confirm_extra_volume(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppExtraVolumeConfirmRequest>,
) -> Json<WebAppExtraVolumeConfirmResponse> {
    let outcome = async {
        let (user_id, service, panel) = upgradable_service(
            &state,
            &caller,
            request.code,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
            fa("api_services.test_not_upgradable"),
            "extra_volume",
        )
        .await?;
        let plan = get_panel_volume_plan(&panel, request.plan_id)
            .ok_or_else(|| Rejection::user(fa("api_services.bad_volume_plan")))?;
        let price = plan.price;
        let storage_gb = plan.storage_gb.as_f64();
        let storage_text = plan.storage_gb.to_py_string();
        let added_bytes = gigabytes_to_bytes(storage_gb);

        required_panel_userid(&service)?;
        let upgrade = Upgrade {
            user_id,
            service: &service,
            panel: &panel,
            price,
        };
        let (new_limit, new_balance) = add_volume(state.ctx(), upgrade, added_bytes)
            .await?
            .ok_or_else(|| Rejection::user(fa("api_services.low_balance")))?;

        let log = LogText::t(
            "admin_logs.webapp_volume_added",
            &[
                ("user_id", &user_id),
                ("code", &request.code),
                ("name", &service.username),
                ("volume", &storage_text),
                ("price", &fmt_int_commas(price)),
                ("balance", &fmt_int_commas(new_balance)),
            ],
        );
        state.enqueue_log_markdown(log_type::OTHER, log).await;
        Ok(WebAppExtraVolumeConfirmResponse {
            ok: true,
            new_balance: Some(new_balance),
            new_total_traffic_bytes: Some(new_limit),
            added_bytes: Some(added_bytes),
            amount_paid: Some(price),
            config_name: Some(service.username.clone()),
            error: None,
        })
    }
    .await;
    let context = format!("extra-volume confirm for service={}", request.code);
    reply(outcome, &context, fa("api_services.add_volume_failed"))
}

async fn transfer_config(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppTransferConfigRequest>,
) -> Json<WebAppTransferConfigResponse> {
    let outcome = async {
        let user_id = authenticate(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let (service, panel) = resolve_owned_service(&state, request.code, user_id).await?;
        ensure_service_action(&state, &service, &panel, "transfer_config").await?;
        let target_id = request.target_user_id;
        if target_id == user_id {
            return Err(Rejection::user(fa("api_services.transfer_to_self")));
        }
        let Some(target) = user_repo::read_user(&state.app.db, target_id).await? else {
            return Err(Rejection::user(fa("api_services.transfer_target_unknown")));
        };
        let (moved, reason) = services::transfer_service(&state.app.db, request.code, target.id).await;
        if !moved {
            return Err(anyhow::anyhow!("service not transferred: {reason}").into());
        }

        let note = async {
            let modify = UserModify {
                note: Some(target.id.to_string()),
                ..UserModify::default()
            };
            panel_client(&panel)
                .modify_user_by_id(required_panel_userid(&service)?, &modify)
                .await?;
            anyhow::Ok(())
        };
        if let Err(err) = note.await {
            tracing::warn!("Failed to update panel note on transfer: {err}");
        }

        let message = fa_with(
            "api_services.transfer_notice",
            &[("code", &request.code), ("user_id", &user_id)],
        );
        if let Err(err) = send_text(state.ctx(), target.id, &message, ParseMode::CustomMarkdown, None).await {
            log_followup_failure(
                &err,
                &format!("transfer notice for service {} failed", request.code),
            );
        }
        let log = LogText::t(
            "admin_logs.webapp_transfer",
            &[
                ("code", &request.code),
                ("user_id", &user_id),
                ("target_id", &target.id),
            ],
        );
        state.enqueue_log_markdown(log_type::OTHER, log).await;
        Ok(WebAppTransferConfigResponse {
            ok: true,
            target_user_id: Some(target.id),
            error: None,
        })
    }
    .await;
    let context = format!("transfer config for service={}", request.code);
    reply(outcome, &context, fa("api_services.transfer_failed"))
}
