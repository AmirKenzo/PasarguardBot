use axum::extract::State;
use pgb_services::webapp::purchase::{
    BuyPanelItem, BuyPlanItem, PurchaseRequest, confirm_purchase, generate_buy_username, get_buy_options,
    get_panel_plans, preview_purchase,
};

use super::auth::{authenticate_request, reply, verify_caller};
use crate::auth::webapp::GENERIC_ERROR;
use crate::extract::{Body, Caller};
use crate::models::webapp::buy::{
    WebAppBuyConfirmRequest, WebAppBuyConfirmResponse, WebAppBuyOptionsRequest, WebAppBuyOptionsResponse,
    WebAppBuyPanelItem, WebAppBuyPlanItem, WebAppBuyPlansRequest, WebAppBuyPlansResponse,
    WebAppBuyPreviewRequest, WebAppBuyPreviewResponse, WebAppBuyUsernameRequest, WebAppBuyUsernameResponse,
};
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/webapp/buy/options", get_buy_options_handler)
        .post("/webapp/buy/plans", get_buy_plans)
        .post("/webapp/buy/username", generate_buy_username_handler)
        .post("/webapp/buy/preview", preview_buy)
        .post("/webapp/buy/confirm", confirm_buy)
}

impl From<BuyPanelItem> for WebAppBuyPanelItem {
    fn from(panel: BuyPanelItem) -> Self {
        Self {
            code: panel.code,
            name: panel.name,
            display_mode: panel.display_mode,
            durations: panel.durations,
        }
    }
}

impl From<BuyPlanItem> for WebAppBuyPlanItem {
    fn from(plan: BuyPlanItem) -> Self {
        Self {
            id: plan.id,
            storage: plan.storage,
            duration: plan.duration,
            price: plan.price,
            plan_type: plan.plan_type,
            data_limit_reset_strategy: plan.data_limit_reset_strategy,
            ip_limit: plan.ip_limit,
        }
    }
}

async fn get_buy_options_handler(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppBuyOptionsRequest>,
) -> Json<WebAppBuyOptionsResponse> {
    let outcome = async {
        verify_caller(&state, &caller, &request.auth).await?;
        let options = get_buy_options(state.ctx()).await?;
        Ok(WebAppBuyOptionsResponse {
            ok: true,
            single_panel_buy_mode: options.single_panel_buy_mode,
            panels: options.panels.into_iter().map(Into::into).collect(),
            error: None,
        })
    }
    .await;
    reply(outcome, "Webapp get_buy_options", GENERIC_ERROR)
}

async fn get_buy_plans(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppBuyPlansRequest>,
) -> Json<WebAppBuyPlansResponse> {
    let outcome = async {
        verify_caller(&state, &caller, &request.auth).await?;
        let found = get_panel_plans(state.ctx(), request.panel_code, request.duration).await?;
        Ok(WebAppBuyPlansResponse {
            ok: true,
            panel: Some(found.panel.into()),
            durations: found.durations,
            plans: found.plans.into_iter().map(Into::into).collect(),
            error: None,
        })
    }
    .await;
    reply(outcome, "Webapp get_buy_plans", GENERIC_ERROR)
}

async fn generate_buy_username_handler(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppBuyUsernameRequest>,
) -> Json<WebAppBuyUsernameResponse> {
    let outcome = async {
        verify_caller(&state, &caller, &request.auth).await?;
        let username = generate_buy_username(state.ctx(), request.panel_code).await?;
        Ok(WebAppBuyUsernameResponse {
            ok: true,
            username: Some(username),
            error: None,
        })
    }
    .await;
    reply(outcome, "Webapp generate_buy_username", GENERIC_ERROR)
}

fn purchase_request(user_id: i64, request: &WebAppBuyPreviewRequest) -> PurchaseRequest<'_> {
    PurchaseRequest {
        user_id,
        panel_code: request.panel_code,
        plan_id: request.plan_id,
        username: &request.username,
        discount_code: request.discount_code.as_deref(),
    }
}

async fn preview_buy(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppBuyPreviewRequest>,
) -> Json<WebAppBuyPreviewResponse> {
    let outcome = async {
        let user_id = authenticate_request(&state, &caller, &request.auth).await?;
        let preview = preview_purchase(state.ctx(), &purchase_request(user_id, &request)).await?;
        Ok(WebAppBuyPreviewResponse {
            ok: true,
            panel_name: Some(preview.panel_name),
            plan: Some(preview.plan.into()),
            username: Some(preview.username),
            base_price: Some(preview.base_price),
            final_price: Some(preview.final_price),
            discount_percent: preview.discount_percent,
            balance: Some(preview.balance),
            balance_after: Some(preview.balance_after),
            can_pay: preview.can_pay,
            locations: preview.locations,
            error: None,
        })
    }
    .await;
    reply(outcome, "Webapp preview_buy", GENERIC_ERROR)
}

async fn confirm_buy(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppBuyConfirmRequest>,
) -> Json<WebAppBuyConfirmResponse> {
    let outcome = async {
        let user_id = authenticate_request(&state, &caller, &request.auth).await?;
        let receipt = confirm_purchase(state.ctx(), &purchase_request(user_id, &request)).await?;
        Ok(WebAppBuyConfirmResponse {
            ok: true,
            service_code: Some(receipt.service_code),
            username: Some(receipt.username),
            panel_name: Some(receipt.panel_name),
            volume_bytes: Some(receipt.volume_bytes),
            duration: Some(receipt.duration),
            ip_limit: Some(receipt.ip_limit),
            subscription_url: Some(receipt.subscription_url),
            subscription_links_text: Some(receipt.subscription_links_text),
            single_config_links_text: receipt.single_config_links_text,
            amount_paid: Some(receipt.amount_paid),
            new_balance: Some(receipt.new_balance),
            creation_time_ms: Some(receipt.creation_time_ms),
            ..WebAppBuyConfirmResponse::default()
        })
    }
    .await;
    reply(outcome, "Webapp confirm_buy", GENERIC_ERROR)
}
