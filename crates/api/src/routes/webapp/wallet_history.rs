use axum::extract::State;
use pgb_domain::repo::wallet_ledger::{self, LedgerKind};

use super::GENERIC_ERROR;
use super::balance::{Flow, auth_user, finish};
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::webapp::wallet_history::{WebAppWalletHistoryRequest, WebAppWalletHistoryResponse};
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new().post("/webapp/wallet/history", get_wallet_history)
}

async fn get_wallet_history(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppWalletHistoryRequest>,
) -> ApiResult<Json<WebAppWalletHistoryResponse>> {
    let result: Flow<WebAppWalletHistoryResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let (rows, total) = wallet_ledger::list_for_user(
            &state.app.db,
            user_id,
            request.page,
            request.limit,
            LedgerKind::All,
        )
        .await?;
        Ok(WebAppWalletHistoryResponse {
            ok: true,
            entries: rows.into_iter().map(Into::into).collect(),
            total,
            page: request.page,
            limit: request.limit,
            total_pages: (total + request.limit - 1) / request.limit,
            error: None,
        })
    }
    .await;
    finish("Webapp get_wallet_history failed", result, Some(GENERIC_ERROR))
}
