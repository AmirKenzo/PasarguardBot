use axum::extract::State;
use indexmap::IndexMap;
use pgb_core::i18n::{fa, fa_with};
use pgb_domain::models::IrGatewayPayment;
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::ir_gateway_payments;
use pgb_services::Ctx;
use pgb_services::payments::ir_gateways::{GatewayError, Provider, status_label, verify_payment};

use super::payment_page::{ResultView, Tone, render_result_page, return_links};
use crate::error::{ApiResult, HttpError};
use crate::extract::{PathParams, RawQuery};
use crate::response::Reply;
use crate::routing::Router;
use crate::state::ApiState;

const MAX_PARAM_LENGTH: usize = 128;

pub fn router() -> Router {
    Router::new().get("/payments/{gateway}/callback", ir_gateway_callback)
}

fn param(params: &IndexMap<String, String>, key: &str) -> String {
    params.get(key).map_or("", |value| py_strip(value)).to_string()
}

pub fn parse_callback(provider: Provider, params: &IndexMap<String, String>) -> (String, bool) {
    match provider {
        Provider::Zarinpal => (
            param(params, "Authority"),
            param(params, "Status").to_uppercase() != "OK",
        ),
        Provider::Zibal => (param(params, "trackId"), param(params, "success") != "1"),
    }
}

pub async fn handle_callback(
    ctx: &Ctx,
    provider: Provider,
    params: &IndexMap<String, String>,
) -> anyhow::Result<Option<IrGatewayPayment>> {
    let (authority, buyer_canceled) = parse_callback(provider, params);
    if authority.is_empty() {
        return Ok(None);
    }
    let Some(payment) =
        ir_gateway_payments::get_by_authority(&ctx.app.db, provider.key(), &authority).await?
    else {
        return Ok(None);
    };
    Ok(Some(verify_payment(ctx, payment, buyer_canceled).await?))
}

async fn ir_gateway_callback(
    State(state): State<ApiState>,
    path: PathParams,
    query: RawQuery,
) -> ApiResult<Reply> {
    let ctx = state.ctx();
    let gateway = path.get("gateway").unwrap_or("");
    let provider = Provider::from_key(gateway).ok_or_else(|| HttpError::new(404, "Unknown gateway"))?;
    let links = return_links(ctx).await;

    let params: IndexMap<String, String> = query
        .to_map()
        .into_iter()
        .map(|(key, value)| (key, value.chars().take(MAX_PARAM_LENGTH).collect()))
        .collect();
    let (authority, _) = parse_callback(provider, &params);
    if authority.is_empty() {
        let view = ResultView::new(
            Tone::Danger,
            fa("payment_page.bad_request"),
            fa("payment_page.no_payment_id"),
        );
        return Ok(render_result_page(&view, &links, provider.title()));
    }
    let payment = match handle_callback(ctx, provider, &params).await {
        Ok(payment) => payment,
        Err(err) => {
            match err.downcast_ref::<GatewayError>() {
                Some(failure) => tracing::warn!(
                    "{} callback for {authority} failed: {}",
                    provider.key(),
                    failure.message
                ),
                None => tracing::error!("{} callback for {authority} crashed: {err:#}", provider.key()),
            }
            None
        }
    };

    let Some(payment) = payment else {
        let mut view = ResultView::new(
            Tone::Danger,
            fa("payment_page.not_found"),
            fa("payment_page.not_registered"),
        );
        view.note = Some(fa("payment_page.check_in_bot").into());
        return Ok(render_result_page(&view, &links, provider.title()));
    };

    let order_row = (
        fa("payment_page.order_id").to_string(),
        payment.order_id.clone(),
        true,
    );
    let view = match payment.status.as_str() {
        "completed" => {
            let ref_id = payment.ref_id.clone().filter(|value| !value.is_empty());
            let mut rows = vec![
                (
                    fa("payment_page.tracking_code").to_string(),
                    ref_id.clone().unwrap_or_else(|| "—".to_string()),
                    ref_id.is_some(),
                ),
                order_row,
            ];
            if let Some(card_pan) = payment.card_pan.clone().filter(|value| !value.is_empty()) {
                rows.push((fa("payment_page.payer_card").to_string(), card_pan, false));
            }
            ResultView {
                amount: Some(payment.amount),
                rows,
                sandbox: payment.sandbox,
                ..ResultView::new(
                    Tone::Success,
                    fa("payment_page.paid"),
                    fa("payment_page.wallet_charged"),
                )
            }
        }
        "pending" => ResultView {
            amount: Some(payment.amount),
            rows: vec![order_row],
            sandbox: payment.sandbox,
            retry: true,
            ..ResultView::new(
                Tone::Warning,
                fa("payment_page.pending"),
                fa("payment_page.not_confirmed_yet"),
            )
        },
        other => ResultView {
            amount: Some(payment.amount),
            rows: vec![order_row],
            note: Some(fa("payment_page.refund_by_bank").into()),
            sandbox: payment.sandbox,
            ..ResultView::new(
                Tone::Danger,
                fa_with("payment_page.payment_status", &[("status", &status_label(other))]),
                fa("payment_page.failed"),
            )
        },
    };
    Ok(render_result_page(&view, &links, provider.title()))
}
