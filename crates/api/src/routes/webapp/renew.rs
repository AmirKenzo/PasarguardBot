use axum::extract::State;
use pgb_core::i18n::fa;
use pgb_domain::format::time_date;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{discount_codes, plans, user as user_repo};
use pgb_services::LogText;
use pgb_services::billing::panel_tools::{panel_client, panel_renew_time_add_mode};
use pgb_services::billing::renewal::{
    PaidRenewalError, PanelUsage, execute_paid_service_renewal, volume_text,
};
use pgb_services::billing::sticky_discount::claim_discount_use;
use pgb_services::payments::support::log_type;
use pgb_services::users::locks::with_service_lock;

use super::auth::{Outcome, Rejection, authenticate, reply};
use super::services::{
    GENERIC_ERROR, ensure_service_action, is_fair_usage_service, is_test, owned_service, service_panel,
};
use crate::extract::{Body, Caller};
use crate::models::webapp::renew::{
    RenewPlanItem, WebAppRenewConfirmRequest, WebAppRenewConfirmResponse, WebAppRenewOptionsRequest,
    WebAppRenewOptionsResponse,
};
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/webapp/renew/options", get_renew_options)
        .post("/webapp/renew/confirm", confirm_renew)
}

fn is_fair(plan_type: &str) -> bool {
    plan_type == "fair_usage" || plan_type == "fair"
}

async fn get_renew_options(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppRenewOptionsRequest>,
) -> Json<WebAppRenewOptionsResponse> {
    let outcome = async {
        let user_id = authenticate(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let service = owned_service(&state, request.code, user_id)
            .await
            .ok_or_else(|| Rejection::user(fa("api_services.service_not_found")))?;
        if is_test(&service) {
            return Err(Rejection::user(fa("api_services.test_not_renewable")));
        }
        let panel = service_panel(&state, &service)
            .await?
            .ok_or_else(|| Rejection::user(fa("api_services.panel_not_found")))?;
        ensure_service_action(&state, &service, &panel, "tamdid").await?;

        let db = &state.app.db;
        let panel_name = if panel.name.is_empty() {
            fa("api_services.panel_fallback_name").to_string()
        } else {
            panel.name.clone()
        };
        let durations = plans::get_unique_durations(db, service.in_panel).await;
        let all = plans::get_all_plans(db, service.in_panel, None).await;
        let fair_usage = is_fair_usage_service(&state, &service, panel.code).await;
        let mut filtered: Vec<_> = all
            .into_iter()
            .filter(|plan| {
                if fair_usage {
                    is_fair(&plan.plan_type)
                } else {
                    plan.plan_type != "fair_usage"
                }
            })
            .collect();
        if filtered.is_empty() {
            return Err(Rejection::user(fa("api_services.no_renew_plan")));
        }
        filtered.sort_by(|a, b| a.storage.total_cmp(&b.storage));
        Ok(WebAppRenewOptionsResponse {
            ok: true,
            service_code: Some(request.code.to_string()),
            panel_name: Some(panel_name),
            is_fair_usage: fair_usage,
            renew_time_add_mode: panel_renew_time_add_mode(&panel),
            durations: Some(durations),
            plans: Some(filtered.iter().map(RenewPlanItem::from).collect()),
            error: None,
        })
    }
    .await;
    reply(outcome, "Webapp get_renew_options", GENERIC_ERROR)
}

async fn confirm_renew(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppRenewConfirmRequest>,
) -> Json<WebAppRenewConfirmResponse> {
    let precheck: Outcome<bool> = async {
        let user_id = authenticate(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        Ok(owned_service(&state, request.code, user_id).await.is_some())
    }
    .await;
    match precheck {
        Ok(true) => {}
        Ok(false) => {
            return Json(WebAppRenewConfirmResponse::failure(fa(
                "api_services.service_not_found",
            )));
        }
        Err(rejection) => return reply(Err(rejection), "Webapp confirm_renew", GENERIC_ERROR),
    }
    let renewal = confirm_renew_locked(&state, &caller, &request);
    let outcome = with_service_lock(state.ctx(), request.code, renewal)
        .await
        .unwrap_or_else(|| Err(Rejection::user(fa("api_common.previous_request_running"))));
    let context = format!("renew confirm for service={}", request.code);
    reply(outcome, &context, fa("api_services.renew_failed"))
}

async fn confirm_renew_locked(
    state: &ApiState,
    caller: &Caller,
    request: &WebAppRenewConfirmRequest,
) -> Outcome<WebAppRenewConfirmResponse> {
    let db = &state.app.db;
    let user_id = authenticate(
        state,
        caller,
        request.init_data.as_deref(),
        request.session_token.as_deref(),
    )
    .await?;
    let service = owned_service(state, request.code, user_id)
        .await
        .ok_or_else(|| Rejection::user(fa("api_services.service_not_found")))?;
    if is_test(&service) {
        return Err(Rejection::user(fa("api_services.test_not_renewable")));
    }
    let plan = plans::get_plan(db, request.plan_id)
        .await
        .filter(|plan| Some(plan.panel_code) == service.in_panel)
        .ok_or_else(|| Rejection::user(fa("api_services.plan_not_found")))?;

    let base_price = plan.price.trunc() as i64;
    let mut price = base_price;
    let mut discount_code = String::new();
    let requested = request.discount_code.as_deref().unwrap_or("").trim();
    if !requested.is_empty() {
        let discount = discount_codes::validate_discount_code(db, requested, Some(user_id))
            .await
            .map_err(Rejection::user)?;
        let percent = discount.discount_percentage;
        price = (base_price - base_price * percent / 100).max(0);
        discount_code = requested.to_string();
    }

    let user = user_repo::read_user(db, user_id)
        .await?
        .ok_or_else(|| Rejection::Internal(anyhow::anyhow!("user {user_id} not found")))?;
    if user.amount.unwrap_or(0) < price {
        return Err(Rejection::user(fa("api_services.renew_low_balance")));
    }
    let panel = service_panel(state, &service)
        .await?
        .ok_or_else(|| Rejection::user(fa("api_services.panel_not_found")))?;
    ensure_service_action(state, &service, &panel, "tamdid").await?;

    let panel_user = match service.panel_userid {
        Some(id) => panel_client(&panel).get_user_by_id(id).await.ok(),
        None => None,
    };
    let Some(panel_user) = panel_user else {
        return Err(Rejection::user(fa("api_services.panel_unreachable")));
    };

    if !discount_code.is_empty() && !claim_discount_use(state.ctx(), &discount_code, user_id).await {
        return Err(Rejection::user(fa("api_services.discount_used_up")));
    }

    let usage = PanelUsage::from(&panel_user);
    let renewed = execute_paid_service_renewal(state.ctx(), &service, &panel, &plan, price, &usage).await;
    let renewed = match renewed {
        Ok(result) => result,
        Err(err) => {
            if !discount_code.is_empty() {
                discount_codes::release_discount_use(db, &discount_code, user_id).await;
            }
            if err.is::<PaidRenewalError>() {
                return Err(Rejection::user(fa("api_services.renew_debit_failed")));
            }
            tracing::error!("renew panel/db failed for service={}: {err:#}", request.code);
            return Err(Rejection::user(fa("api_services.renew_refunded")));
        }
    };

    let (new_volume, new_balance) = (renewed.data_limit, renewed.balance);
    let volume_text = volume_text(new_volume, 2);
    let stamp = time_date(None).map_err(anyhow::Error::from)?;
    let log = LogText::t(
        "admin_logs.webapp_renewed",
        &[
            ("user_id", &user_id),
            ("date", &stamp.mf),
            ("jalali_date", &stamp.jf),
            ("code", &request.code),
            ("name", &service.username),
            ("volume", &volume_text),
            ("price", &fmt_int_commas(price)),
            ("balance", &fmt_int_commas(new_balance)),
        ],
    );
    state.enqueue_log_markdown(log_type::OTHER, log).await;

    Ok(WebAppRenewConfirmResponse {
        ok: true,
        new_balance: Some(new_balance),
        new_volume_bytes: Some(new_volume),
        amount_paid: Some(price),
        config_name: Some(service.username.clone()),
        ..WebAppRenewConfirmResponse::default()
    })
}
