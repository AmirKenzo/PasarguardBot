use axum::extract::State;
use pgb_domain::repo::{
    cryptopayments, ir_gateway_payments, stars_transactions, tonpays_invoices, transactions,
};
use pgb_services::payments::ir_gateways::Provider;

use super::GENERIC_ERROR;
use super::balance::{Flow, auth_user, finish};
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::webapp::transactions::{
    WebAppTransactionItem, WebAppTransactionsRequest, WebAppTransactionsResponse,
};
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new().post("/webapp/transactions", get_webapp_transactions)
}

fn item(
    id: String,
    type_key: &str,
    currency: Option<String>,
    amount: i64,
    status: String,
    created_at: i64,
    emoji: &str,
) -> WebAppTransactionItem {
    WebAppTransactionItem {
        id,
        type_key: type_key.to_string(),
        currency,
        amount,
        status,
        created_at,
        emoji: emoji.to_string(),
    }
}

async fn get_webapp_transactions(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppTransactionsRequest>,
) -> ApiResult<Json<WebAppTransactionsResponse>> {
    let result: Flow<WebAppTransactionsResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let db = &state.app.db;
        let (page, limit) = (request.page, request.limit);
        let crypto_txs = cryptopayments::get_user_all_crypto_transactions(db, user_id, None).await;
        let (card_txs, stars_txs, tonpays_txs, ir_gateway_txs) = tokio::try_join!(
            transactions::get_user_all_transactions(db, user_id, None),
            stars_transactions::get_user_all_transactions(db, user_id, None),
            tonpays_invoices::list_for_user(db, user_id, None),
            ir_gateway_payments::list_for_user(db, user_id, None, None),
        )?;

        let mut items = Vec::new();
        for tx in card_txs {
            items.push(item(
                format!("tx_{}", tx.id),
                "manual_card",
                None,
                tx.amount,
                tx.status.as_str().to_string(),
                tx.created_at,
                "💳",
            ));
        }
        for tx in stars_txs {
            let status = match tx.status.as_str() {
                "approved" => "approved",
                "pending" => "pending",
                _ => "rejected",
            };
            items.push(item(
                format!("stars_{}", tx.id),
                "stars",
                None,
                tx.amount,
                status.into(),
                tx.created_at,
                "⭐",
            ));
        }
        for tx in crypto_txs {
            let status = match tx.status.as_deref() {
                Some("Paid") => "approved",
                Some("Pending") => "pending",
                _ => "rejected",
            };
            items.push(item(
                format!("crypto_{}", tx.order_id),
                "crypto",
                tx.arz
                    .as_deref()
                    .filter(|arz| !arz.is_empty())
                    .map(str::to_uppercase),
                tx.amount_irt,
                status.into(),
                tx.createtime,
                "💰",
            ));
        }
        for tx in tonpays_txs {
            let status = if tx.status == "completed" {
                "approved"
            } else if tonpays_invoices::OPEN_STATUSES.contains(&tx.status.as_str()) {
                "pending"
            } else {
                "rejected"
            };
            items.push(item(
                format!("tonpays_{}", tx.id),
                "tonpays",
                None,
                tx.amount,
                status.into(),
                tx.created_at,
                "💎",
            ));
        }
        for tx in ir_gateway_txs {
            let status = if tx.status == "completed" {
                "approved"
            } else if ir_gateway_payments::OPEN_STATUSES.contains(&tx.status.as_str()) {
                "pending"
            } else {
                "rejected"
            };
            let emoji = Provider::from_key(&tx.gateway).map_or("🏦", Provider::emoji);
            items.push(item(
                format!("{}_{}", tx.gateway, tx.id),
                &tx.gateway,
                None,
                tx.amount,
                status.into(),
                tx.created_at,
                emoji,
            ));
        }

        items.sort_by_key(|entry| std::cmp::Reverse(entry.created_at));
        let total = items.len() as i64;
        let start = ((page - 1) * limit) as usize;
        let page_items: Vec<_> = items.into_iter().skip(start).take(limit as usize).collect();
        let total_pages = if limit > 0 { (total + limit - 1) / limit } else { 0 };
        Ok(WebAppTransactionsResponse {
            ok: true,
            transactions: page_items,
            total,
            page,
            limit,
            total_pages,
            error: None,
        })
    }
    .await;
    finish(
        "Webapp get_webapp_transactions failed",
        result,
        Some(GENERIC_ERROR),
    )
}
