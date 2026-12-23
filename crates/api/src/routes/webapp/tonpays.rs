use axum::extract::State;
use pgb_core::i18n::fa;
use pgb_domain::models::TonPaysInvoice;
use pgb_domain::repo::tonpays_invoices;
use pgb_services::payments::receipts::looks_like_image;
use pgb_services::payments::support::log_type;
use pgb_services::payments::tonpays::{self, TonPaysError};

use super::balance::{Fail, Flow, auth_user, finish};
use crate::error::ApiResult;
use crate::extract::{Body, Caller, Form};
use crate::models::webapp::balance::{
    BalanceAmountRequest, BalanceAuthRequest, BalanceTonPaysInvoiceRequest, BalanceTonPaysInvoiceResponse,
    BalanceTonPaysReceiptForm, TonPaysInvoiceView,
};
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/webapp/balance/deposit/tonpays", deposit_tonpays)
        .post("/webapp/balance/tonpays/open", latest_open_tonpays)
        .post("/webapp/balance/tonpays/status", tonpays_status)
        .post("/webapp/balance/tonpays/change-card", tonpays_change_card)
        .post("/webapp/balance/tonpays/receipt", tonpays_receipt)
}

fn view(invoice: &TonPaysInvoice) -> TonPaysInvoiceView {
    TonPaysInvoiceView {
        id: invoice.id,
        invoice_id: invoice.invoice_id.clone(),
        mode: invoice.mode.clone(),
        amount: invoice.amount,
        final_amount: invoice.final_amount.filter(|amount| *amount != 0),
        status: invoice.status.clone(),
        status_label: tonpays::status_label(&invoice.status),
        invoice_url: invoice.invoice_url.clone(),
        web_invoice_url: invoice.web_invoice_url.clone(),
        card_number: invoice.card_number.clone(),
        card_name: invoice.card_name.clone(),
        receipt_sent: invoice.receipt_sent,
    }
}

fn gateway_fail(err: anyhow::Error) -> Fail {
    match err.downcast::<TonPaysError>() {
        Ok(err) => Fail::Refused(err.message),
        Err(err) => Fail::Internal(err),
    }
}

async fn owned(state: &ApiState, user_id: i64, local_id: i64) -> Flow<TonPaysInvoice> {
    tonpays_invoices::get_for_user(&state.app.db, local_id, user_id)
        .await?
        .ok_or_else(|| Fail::refused(fa("api_tonpays.invoice_not_found")))
}

fn with_invoice(message: Option<&str>, invoice: &TonPaysInvoice) -> BalanceTonPaysInvoiceResponse {
    BalanceTonPaysInvoiceResponse {
        ok: true,
        message: message.map(str::to_string),
        invoice: Some(view(invoice)),
        error: None,
    }
}

async fn deposit_tonpays(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceAmountRequest>,
) -> ApiResult<Json<BalanceTonPaysInvoiceResponse>> {
    let result: Flow<BalanceTonPaysInvoiceResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let invoice = tonpays::create_deposit(&state, user_id, request.amount, "webapp", log_type::CRYPTO)
            .await
            .map_err(gateway_fail)?;
        Ok(with_invoice(Some(fa("api_tonpays.invoice_created")), &invoice))
    }
    .await;
    finish(
        "TonPays deposit failed",
        result,
        Some(fa("api_tonpays.invoice_failed")),
    )
}

async fn latest_open_tonpays(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceAuthRequest>,
) -> ApiResult<Json<BalanceTonPaysInvoiceResponse>> {
    let result: Flow<BalanceTonPaysInvoiceResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let invoices = tonpays_invoices::list_for_user(&state.app.db, user_id, None).await?;
        let latest = invoices
            .iter()
            .find(|invoice| tonpays_invoices::OPEN_STATUSES.contains(&invoice.status.as_str()));
        Ok(BalanceTonPaysInvoiceResponse {
            ok: true,
            message: None,
            invoice: latest.map(view),
            error: None,
        })
    }
    .await;
    finish("TonPays open lookup failed", result, None)
}

async fn tonpays_status(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceTonPaysInvoiceRequest>,
) -> ApiResult<Json<BalanceTonPaysInvoiceResponse>> {
    let result: Flow<BalanceTonPaysInvoiceResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let invoice = owned(&state, user_id, request.invoice).await?;
        let invoice = tonpays::refresh_invoice(&state, invoice)
            .await
            .map_err(gateway_fail)?;
        Ok(with_invoice(None, &invoice))
    }
    .await;
    finish("TonPays status failed", result, None)
}

async fn tonpays_change_card(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceTonPaysInvoiceRequest>,
) -> ApiResult<Json<BalanceTonPaysInvoiceResponse>> {
    let result: Flow<BalanceTonPaysInvoiceResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let invoice = owned(&state, user_id, request.invoice).await?;
        let data = tonpays::change_card(&state, &invoice)
            .await
            .map_err(gateway_fail)?;
        let invoice = tonpays_invoices::get(&state.app.db, invoice.id)
            .await?
            .unwrap_or(invoice);
        let exhausted = data
            .get("change_card_exhausted")
            .is_some_and(pgb_services::payments::support::truthy);
        let message = if exhausted {
            fa("api_tonpays.no_other_card")
        } else {
            fa("api_tonpays.card_replaced")
        };
        Ok(with_invoice(Some(message), &invoice))
    }
    .await;
    finish("TonPays change card failed", result, None)
}

async fn tonpays_receipt(
    State(state): State<ApiState>,
    caller: Caller,
    Form(form): Form<BalanceTonPaysReceiptForm>,
) -> ApiResult<Json<BalanceTonPaysInvoiceResponse>> {
    let result: Flow<BalanceTonPaysInvoiceResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            form.init_data.as_deref(),
            form.session_token.as_deref(),
        )
        .await?;
        let row = owned(&state, user_id, form.invoice).await?;
        let filename = form
            .file
            .filename
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "receipt.jpg".into());
        let content_type = form.file.content_type.clone().unwrap_or_default().to_lowercase();
        if !looks_like_image(Some(&filename), Some(&content_type)) {
            return Err(Fail::refused(fa("api_tonpays.not_an_image")));
        }
        let content_type = if content_type.is_empty() {
            "image/jpeg".to_string()
        } else {
            content_type
        };
        let row = tonpays::submit_receipt(&state, row, &form.file.data, &filename, &content_type)
            .await
            .map_err(gateway_fail)?;
        Ok(with_invoice(Some(fa("api_tonpays.receipt_sent")), &row))
    }
    .await;
    finish("TonPays receipt failed", result, None)
}
