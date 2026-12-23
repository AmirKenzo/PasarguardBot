use axum::extract::State;
use pgb_core::i18n::fa;
use pgb_domain::models::IrGatewayPayment;
use pgb_domain::repo::ir_gateway_payments;
use pgb_services::payments::ir_gateways::{self, GatewayError};
use pgb_services::payments::support::log_type;

use super::balance::{Fail, Flow, auth_user, finish};
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::webapp::balance::{
    BalanceIrGatewayDepositRequest, BalanceIrGatewayOpenRequest, BalanceIrGatewayPaymentRequest,
    BalanceIrGatewayPaymentResponse, IrGatewayPaymentView,
};
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/webapp/balance/ir-gateway/deposit", deposit_ir_gateway)
        .post("/webapp/balance/ir-gateway/open", latest_open_ir_gateway)
        .post("/webapp/balance/ir-gateway/status", ir_gateway_status)
}

fn is_open(payment: &IrGatewayPayment) -> bool {
    ir_gateway_payments::OPEN_STATUSES.contains(&payment.status.as_str())
}

fn view(payment: &IrGatewayPayment) -> IrGatewayPaymentView {
    IrGatewayPaymentView {
        id: payment.id,
        gateway: payment.gateway.clone(),
        gateway_title: ir_gateways::gateway_title(&payment.gateway),
        order_id: payment.order_id.clone(),
        amount: payment.amount,
        status: payment.status.clone(),
        status_label: ir_gateways::status_label(&payment.status),
        sandbox: payment.sandbox,
        payment_url: is_open(payment)
            .then(|| ir_gateways::payment_url(payment))
            .flatten(),
        ref_id: payment.ref_id.clone(),
    }
}

fn gateway_fail(err: anyhow::Error) -> Fail {
    match err.downcast::<GatewayError>() {
        Ok(err) => Fail::Refused(err.message),
        Err(err) => Fail::Internal(err),
    }
}

fn with_payment(
    message: Option<&str>,
    payment: Option<&IrGatewayPayment>,
) -> BalanceIrGatewayPaymentResponse {
    BalanceIrGatewayPaymentResponse {
        ok: true,
        message: message.map(str::to_string),
        payment: payment.map(view),
        error: None,
    }
}

async fn deposit_ir_gateway(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceIrGatewayDepositRequest>,
) -> ApiResult<Json<BalanceIrGatewayPaymentResponse>> {
    let result: Flow<BalanceIrGatewayPaymentResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let payment = ir_gateways::create_deposit(
            &state,
            &request.gateway,
            user_id,
            request.amount,
            "webapp",
            log_type::CRYPTO,
        )
        .await
        .map_err(gateway_fail)?;
        Ok(with_payment(
            Some(fa("api_gateways.link_created")),
            Some(&payment),
        ))
    }
    .await;
    finish(
        &format!("{} deposit failed", request.gateway),
        result,
        Some(fa("api_gateways.link_failed")),
    )
}

async fn latest_open_ir_gateway(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceIrGatewayOpenRequest>,
) -> ApiResult<Json<BalanceIrGatewayPaymentResponse>> {
    let result: Flow<BalanceIrGatewayPaymentResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let payments =
            ir_gateway_payments::list_for_user(&state.app.db, user_id, Some(&request.gateway), None).await?;
        Ok(with_payment(None, payments.iter().find(|p| is_open(p))))
    }
    .await;
    finish("IR gateway open lookup failed", result, None)
}

async fn ir_gateway_status(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceIrGatewayPaymentRequest>,
) -> ApiResult<Json<BalanceIrGatewayPaymentResponse>> {
    let result: Flow<BalanceIrGatewayPaymentResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let Some(payment) =
            ir_gateway_payments::get_for_user(&state.app.db, request.payment, user_id).await?
        else {
            return Err(Fail::refused(fa("api_gateways.payment_not_found")));
        };
        let payment = ir_gateways::verify_payment(&state, payment, false)
            .await
            .map_err(gateway_fail)?;
        Ok(with_payment(None, Some(&payment)))
    }
    .await;
    finish("IR gateway status failed", result, None)
}
