use axum::extract::State;
use pgb_core::i18n::fa;
use pgb_domain::pyfmt::py_strip;
use serde_json::{Map, Value};

use crate::auth::panel;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, page_meta};
use crate::models::panel::plans::{
    PLAN_TYPES, PanelPlanDeleteRequest, PanelPlanRow, PanelPlanSaveRequest, PanelPlansRequest,
    PanelPlansResponse, RESET_STRATEGIES,
};
use crate::panel_ops::resellers::{forms, mutations, queries};
use crate::response::Failure;
use crate::routing::Router;
use crate::state::ApiState;
use crate::{ApiResult, Json};

pub fn router() -> Router {
    Router::new()
        .post("/panel/plans", list_plans)
        .post("/panel/plans/save", save_plan)
        .post("/panel/plans/delete", delete_plan)
}

fn known_or<'a>(value: &'a str, allowed: &[&str], fallback: &'a str) -> &'a str {
    if allowed.contains(&value) { value } else { fallback }
}

async fn list_plans(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelPlansRequest>,
) -> ApiResult<Json<PanelPlansResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |_| async move {
        let db = &state.app.db;
        let (plans, total) = queries::list_plans(
            db,
            py_strip(&payload.panel),
            payload.page,
            payload.limit,
            &payload.sort,
        )
        .await?;
        let mut codes: Vec<i64> = plans.iter().map(|plan| plan.panel_code).collect();
        codes.sort_unstable();
        codes.dedup();
        let panels = queries::panel_names_for(db, &codes).await?;
        let rows = plans
            .iter()
            .map(|plan| PanelPlanRow {
                id: plan.id,
                panel_code: plan.panel_code,
                panel: panels.get(&plan.panel_code).cloned(),
                storage: plan.storage,
                duration: plan.duration,
                price: plan.price,
                plan_type: plan.plan_type.clone(),
                data_limit_reset_strategy: plan.data_limit_reset_strategy.clone(),
                ip_limit: plan.ip_limit,
                display_button_text: plan.display_button_text.clone(),
                button_style: plan.button_style.clone(),
                button_icon: plan.button_icon,
            })
            .collect();
        Ok(PanelPlansResponse {
            plans: rows,
            meta: page_meta(total, payload.page, payload.limit),
            ..PanelPlansResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn save_plan(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelPlanSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let auth = payload.auth.clone();
    panel::run(state, &caller, &auth, |actor| async move {
        let db = &state.app.db;
        if queries::get_panel(db, payload.panel_code).await?.is_none() {
            return Ok(ActionResponse::failure(fa("api_common.panel_code_not_found")));
        }
        let Ok(icon) = forms::parse_icon(&payload.button_icon) else {
            return Ok(ActionResponse::failure(fa("api_common.bad_emoji_id")));
        };
        let text = py_strip(&payload.display_button_text);
        let mut values = Map::new();
        values.insert("panel_code".into(), payload.panel_code.into());
        values.insert("storage".into(), payload.storage.into());
        values.insert("duration".into(), payload.duration.into());
        values.insert("price".into(), payload.price.into());
        values.insert(
            "plan_type".into(),
            known_or(&payload.plan_type, &PLAN_TYPES, "volume").into(),
        );
        values.insert(
            "data_limit_reset_strategy".into(),
            known_or(&payload.data_limit_reset_strategy, &RESET_STRATEGIES, "no_reset").into(),
        );
        values.insert("ip_limit".into(), payload.ip_limit.into());
        values.insert(
            "display_button_text".into(),
            (!text.is_empty()).then(|| text.to_string()).into(),
        );
        values.insert(
            "button_style".into(),
            forms::parse_style(&payload.button_style).into(),
        );
        values.insert("button_icon".into(), icon.map_or(Value::Null, Value::from));

        if let Some(plan_id) = payload.plan_id
            && queries::get_plan(db, plan_id).await?.is_none()
        {
            return Ok(ActionResponse::failure(fa("api_common.plan_id_not_found")));
        }
        mutations::upsert_plan(db, &actor, payload.plan_id, values).await?;
        Ok(ActionResponse {
            message: Some(
                if payload.plan_id.is_some() {
                    fa("api_plans.saved")
                } else {
                    fa("api_plans.added")
                }
                .into(),
            ),
            ..ActionResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn delete_plan(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelPlanDeleteRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        if !mutations::delete_plan(&state.app.db, &actor, payload.plan_id).await? {
            return Ok(ActionResponse::failure(fa("api_common.plan_id_not_found")));
        }
        Ok(ActionResponse {
            message: Some(fa("api_plans.deleted").into()),
            ..ActionResponse::default()
        })
    })
    .await
    .map(Json)
}
