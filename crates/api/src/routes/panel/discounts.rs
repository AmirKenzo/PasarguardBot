use axum::extract::State;
use pgb_core::i18n::fa;
use pgb_core::time::now_secs;
use pgb_domain::models::DiscountCode;
use pgb_domain::pyfmt::py_strip;
use serde_json::Map;

use crate::auth::panel;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, page_meta};
use crate::models::panel::marketing::{
    PanelDiscountDeleteRequest, PanelDiscountRow, PanelDiscountSaveRequest, PanelDiscountsRequest,
    PanelDiscountsResponse,
};
use crate::panel_ops::resellers::{mutations, queries};
use crate::response::Failure;
use crate::routing::Router;
use crate::state::ApiState;
use crate::{ApiResult, Json};

pub fn router() -> Router {
    Router::new()
        .post("/panel/discounts", list_discounts)
        .post("/panel/discounts/save", save_discount)
        .post("/panel/discounts/delete", delete_discount)
}

fn row(item: &DiscountCode, now: i64) -> PanelDiscountRow {
    let usage_limit = item.usage_limit.unwrap_or(0);
    let times_used = item.times_used.unwrap_or(0);
    PanelDiscountRow {
        id: item.id,
        code: item.code.clone(),
        discount_percentage: item.discount_percentage,
        usage_limit,
        times_used,
        per_user_limit: item.per_user_limit,
        expiration_date: item.expiration_date,
        user_id: item.user_id,
        is_public: item.is_public.unwrap_or(false),
        expired: item.expiration_date.is_some_and(|date| date != 0 && date <= now),
        exhausted: usage_limit != 0 && times_used >= usage_limit,
    }
}

async fn list_discounts(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelDiscountsRequest>,
) -> ApiResult<Json<PanelDiscountsResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |_| async move {
        let db = &state.app.db;
        let (rows, total) = queries::list_discounts(db, payload.page, payload.limit).await?;
        let now = now_secs();
        Ok(PanelDiscountsResponse {
            discounts: rows.iter().map(|item| row(item, now)).collect(),
            meta: page_meta(total, payload.page, payload.limit),
            ..PanelDiscountsResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn save_discount(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelDiscountSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let auth = payload.auth.clone();
    panel::run(state, &caller, &auth, |actor| async move {
        let db = &state.app.db;
        let code = py_strip(&payload.code).to_string();
        let mut values = Map::new();
        values.insert("code".into(), code.clone().into());
        values.insert("discount_percentage".into(), payload.discount_percentage.into());
        values.insert("usage_limit".into(), payload.usage_limit.into());
        if let Some(limit) = payload.per_user_limit {
            values.insert("per_user_limit".into(), (limit > 0).then_some(limit).into());
        }
        let expiration = payload
            .expires_days
            .filter(|days| *days != 0)
            .map(|days| now_secs() + days * 86_400);
        values.insert("expiration_date".into(), expiration.into());
        values.insert("user_id".into(), payload.user_id.into());
        values.insert("is_public".into(), payload.is_public.into());

        if let Some(code_id) = payload.code_id {
            if queries::get_discount(db, code_id).await?.is_none() {
                return Ok(ActionResponse::failure(fa("api_discounts.not_found")));
            }
            if let Some(clash) = queries::get_discount_by_code(db, &code).await?
                && clash.id != code_id
            {
                return Ok(ActionResponse::failure(fa("api_discounts.duplicate_code")));
            }
        }

        if mutations::upsert_discount(db, &actor, payload.code_id, values)
            .await?
            .is_none()
        {
            return Ok(ActionResponse::failure(fa("api_discounts.duplicate_code")));
        }
        Ok(ActionResponse {
            message: Some(
                if payload.code_id.is_some() {
                    fa("api_discounts.saved")
                } else {
                    fa("api_discounts.created")
                }
                .into(),
            ),
            ..ActionResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn delete_discount(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelDiscountDeleteRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        if !mutations::delete_discount(&state.app.db, &actor, payload.code_id).await? {
            return Ok(ActionResponse::failure(fa("api_discounts.not_found")));
        }
        Ok(ActionResponse {
            message: Some(fa("api_discounts.deleted").into()),
            ..ActionResponse::default()
        })
    })
    .await
    .map(Json)
}
