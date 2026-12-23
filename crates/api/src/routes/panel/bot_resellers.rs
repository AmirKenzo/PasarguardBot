use pgb_core::i18n::{fa, fa_with};
use std::collections::HashMap;

use axum::extract::State;
use indexmap::IndexMap;
use pgb_core::time::now_secs;
use pgb_domain::models::consts::bot_reseller::{GRANT_APPROVED, GRANT_PENDING};
use pgb_domain::models::{BotReseller, BotResellerGrant, BotResellerService};
use pgb_domain::pyfmt::py_round;
use pgb_domain::repo::bot_reseller::{self as repo, load_group_ids};
use pgb_domain::repo::settings as settings_repo;
use pgb_services::Ctx;
use pgb_services::bot_reseller::core::{MIN_START_KEY, min_start_balance};
use pgb_services::bot_reseller::core::{grant_terms, prices_for};
use pgb_services::bot_reseller::users::user_cost;
use pgb_services::panels::load_panel;
use serde_json::{Map, Value, json};

use crate::auth::panel::{self, PanelActor};
use crate::extract::{Body, Caller};
use crate::models::panel::bot_resellers::{
    BotGrantApproveRequest, BotGrantIdRequest, BotGrantManualRequest, BotGrantRejectRequest, BotGrantRow,
    BotGrantTerms, BotRequestsResponse, BotResellerDetailResponse, BotResellerIdRequest,
    BotResellerNamingRequest, BotResellerRow, BotResellerUserIdRequest, BotResellerUserRow,
    BotResellersResponse, BotServiceGroup, BotServiceGroupsRequest, BotServiceGroupsResponse, BotServiceRow,
    BotServiceSaveRequest, BotServiceToggleRequest, BotServicesResponse, BotSettings, BotSettingsResponse,
    BotSettingsSaveRequest,
};
use crate::models::panel::common::{ActionResponse, PanelRequest};
use crate::models::panel::resellers::PanelPanelOption;
use crate::panel_ops::resellers::bot_reseller::{self as core, Refusable, Refusal, Terms};
use crate::panel_ops::resellers::{audit, queries};
use crate::response::Failure;
use crate::routing::Router;
use crate::state::ApiState;
use crate::{ApiResult, Json};

pub fn router() -> Router {
    Router::new()
        .post("/panel/bot-resellers/services", list_services)
        .post("/panel/bot-resellers/groups", panel_groups)
        .post("/panel/bot-resellers/settings", read_settings)
        .post("/panel/bot-resellers/settings/save", save_settings)
        .post("/panel/bot-resellers/services/toggle", toggle_service)
        .post("/panel/bot-resellers/services/save", save_service)
        .post("/panel/bot-resellers/requests", list_requests)
        .post("/panel/bot-resellers/requests/approve", approve_request)
        .post("/panel/bot-resellers/requests/reject", reject_request)
        .post("/panel/bot-resellers/grant", grant_manually)
        .post("/panel/bot-resellers/grant/terms", update_grant_terms)
        .post("/panel/bot-resellers/grant/revoke", revoke_grant)
        .post("/panel/bot-resellers", list_resellers)
        .post("/panel/bot-resellers/detail", reseller_detail)
        .post("/panel/bot-resellers/suspend", suspend_reseller)
        .post("/panel/bot-resellers/unsuspend", unsuspend_reseller)
        .post("/panel/bot-resellers/naming", set_reseller_naming)
        .post("/panel/bot-resellers/users/delete", delete_reseller_user)
}

fn object(value: Value) -> Option<Map<String, Value>> {
    match value {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

async fn record(
    state: &ApiState,
    actor: &PanelActor,
    action: &str,
    target: Option<i64>,
    detail: Option<Value>,
) {
    audit::record(
        &state.app.db,
        actor,
        action,
        Some("bot_reseller"),
        target.map(|id| id.to_string()),
        detail.and_then(object),
    )
    .await;
}

fn message(text: impl Into<String>) -> ActionResponse {
    ActionResponse {
        message: Some(text.into()),
        ..ActionResponse::default()
    }
}

async fn act<T>(
    state: &ApiState,
    actor: &PanelActor,
    action: &str,
    target: i64,
    outcome: Refusable<T>,
    text: impl FnOnce(T) -> String,
    detail: Option<Value>,
) -> anyhow::Result<ActionResponse> {
    match outcome {
        Ok(result) => {
            record(state, actor, action, Some(target), detail).await;
            Ok(message(text(result)))
        }
        Err(Refusal::Refused(error)) => Ok(ActionResponse::failure(error)),
        Err(Refusal::Internal(err)) => Err(err),
    }
}

fn terms_of(terms: &BotGrantTerms) -> Terms {
    Terms {
        price_per_gb: terms.price_per_gb,
        max_users: terms.max_users,
        max_user_gb: terms.max_user_gb,
        max_user_days: terms.max_user_days,
    }
}

fn terms_json(terms: &BotGrantTerms) -> Value {
    json!({
        "price_per_gb": terms.price_per_gb,
        "max_users": terms.max_users,
        "max_user_gb": terms.max_user_gb,
        "max_user_days": terms.max_user_days,
    })
}

fn panel_options(panels: &IndexMap<i64, String>) -> Vec<PanelPanelOption> {
    panels
        .iter()
        .map(|(code, name)| PanelPanelOption {
            code: *code,
            name: name.clone(),
        })
        .collect()
}

fn service_row(
    service: &BotResellerService,
    panels: &IndexMap<i64, String>,
    resellers: i64,
) -> BotServiceRow {
    BotServiceRow {
        id: service.id,
        panel_code: service.panel_code,
        panel_name: panels.get(&service.panel_code).cloned(),
        name: service.name.clone(),
        description: service.description.clone(),
        group_ids: load_group_ids(Some(&service.group_ids)),
        price_per_gb: service.price_per_gb,
        sale_enabled: service.sale_enabled,
        max_users: service.max_users,
        max_user_gb: service.max_user_gb,
        max_user_days: service.max_user_days,
        resellers,
    }
}

fn grant_row(
    grant: &BotResellerGrant,
    service: Option<&BotResellerService>,
    telegram_id: i64,
    users: i64,
    balance: i64,
) -> BotGrantRow {
    let terms = service.map(|service| grant_terms(grant, service));
    BotGrantRow {
        id: grant.id,
        reseller_id: grant.reseller_id,
        telegram_id,
        service_id: grant.service_id,
        service_name: service.map_or_else(|| "-".to_string(), |service| service.name.clone()),
        status: grant.status.clone(),
        price_per_gb: terms.map_or(0, |terms| terms.price_per_gb),
        max_users: terms.map_or(0, |terms| terms.max_users),
        max_user_gb: terms.map_or(0.0, |terms| terms.max_user_gb),
        max_user_days: terms.map_or(0, |terms| terms.max_user_days),
        own_terms: BotGrantTerms {
            price_per_gb: grant.price_per_gb,
            max_users: grant.max_users,
            max_user_gb: grant.max_user_gb,
            max_user_days: grant.max_user_days,
        },
        users,
        balance,
        reject_reason: grant.reject_reason.clone(),
        requested_at: grant.requested_at,
        decided_at: grant.decided_at.filter(|v| *v != 0),
    }
}

async fn grant_rows(ctx: &Ctx, grants: &[BotResellerGrant]) -> anyhow::Result<Vec<BotGrantRow>> {
    let db = &ctx.app.db;
    let service_ids: Vec<i64> = grants.iter().map(|grant| grant.service_id).collect();
    let services = repo::get_services(db, &service_ids).await?;
    let reseller_ids: Vec<i64> = grants.iter().map(|grant| grant.reseller_id).collect();
    let resellers: HashMap<i64, BotReseller> = repo::list_resellers(db, Some(&reseller_ids))
        .await?
        .into_iter()
        .map(|reseller| (reseller.id, reseller))
        .collect();
    let telegram_ids: Vec<i64> = resellers.values().map(|reseller| reseller.telegram_id).collect();
    let balances = repo::balances(db, &telegram_ids).await?;
    let mut rows = Vec::new();
    for grant in grants {
        let Some(reseller) = resellers.get(&grant.reseller_id) else {
            continue;
        };
        let counts = repo::count_users(db, reseller.id).await?;
        rows.push(grant_row(
            grant,
            services.get(&grant.service_id),
            reseller.telegram_id,
            counts.get(&grant.service_id).copied().unwrap_or(0),
            balances.get(&reseller.telegram_id).copied().unwrap_or(0),
        ));
    }
    Ok(rows)
}

async fn reseller_rows(ctx: &Ctx, resellers: &[BotReseller]) -> anyhow::Result<Vec<BotResellerRow>> {
    let db = &ctx.app.db;
    let telegram_ids: Vec<i64> = resellers.iter().map(|reseller| reseller.telegram_id).collect();
    let balances = repo::balances(db, &telegram_ids).await?;
    let counts = repo::count_all_users(db).await?;
    let totals = repo::usage_totals(db, now_secs() - 86400, None).await?;
    let grants = repo::list_grants(db, None, Some(GRANT_APPROVED), None).await?;
    let service_ids: Vec<i64> = grants.iter().map(|grant| grant.service_id).collect();
    let services = repo::get_services(db, &service_ids).await?;
    let mut names: HashMap<i64, Vec<String>> = HashMap::new();
    for grant in &grants {
        if let Some(service) = services.get(&grant.service_id) {
            names
                .entry(grant.reseller_id)
                .or_default()
                .push(service.name.clone());
        }
    }
    Ok(resellers
        .iter()
        .map(|reseller| {
            let (used, amount) = totals.get(&reseller.id).copied().unwrap_or((0, 0.0));
            BotResellerRow {
                id: reseller.id,
                telegram_id: reseller.telegram_id,
                status: reseller.status.clone(),
                balance: balances.get(&reseller.telegram_id).copied().unwrap_or(0),
                users: counts.get(&reseller.id).copied().unwrap_or(0),
                usage_24h_bytes: used,
                usage_24h_amount: py_round(amount),
                services: names.get(&reseller.id).cloned().unwrap_or_default(),
                username_prefix: reseller.username_prefix.clone(),
                username_suffix: reseller.username_suffix.clone(),
                created_at: reseller.created_at,
            }
        })
        .collect())
}

async fn list_services(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<BotServicesResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload, |_| async move {
        let db = &state.app.db;
        let services = repo::list_services(db, None, false).await?;
        let panels = queries::panel_names(db).await?;
        let mut per_service: HashMap<i64, i64> = HashMap::new();
        for grant in repo::list_grants(db, None, Some(GRANT_APPROVED), None).await? {
            *per_service.entry(grant.service_id).or_insert(0) += 1;
        }
        Ok(BotServicesResponse {
            services: services
                .iter()
                .map(|service| {
                    service_row(
                        service,
                        &panels,
                        per_service.get(&service.id).copied().unwrap_or(0),
                    )
                })
                .collect(),
            panels: panel_options(&panels),
            ..BotServicesResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn panel_groups(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotServiceGroupsRequest>,
) -> ApiResult<Json<BotServiceGroupsResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |_| async move {
        let ctx: &Ctx = state;
        let panel = load_panel(ctx, payload.panel_code)
            .await?
            .filter(|panel| panel.row.kind().supports_resellers());
        let Some(mut panel) = panel else {
            return Ok(BotServiceGroupsResponse::failure(fa(
                "api_bot_resellers.panel_not_found",
            )));
        };
        let groups = match core::panel_groups(ctx, &mut panel).await {
            Ok(groups) => groups,
            Err(err) => {
                tracing::warn!(
                    "bot reseller groups fetch failed panel={}: {err}",
                    payload.panel_code
                );
                return Ok(BotServiceGroupsResponse::failure(fa(
                    "api_bot_resellers.groups_not_loaded",
                )));
            }
        };
        Ok(BotServiceGroupsResponse {
            groups: groups
                .into_iter()
                .map(|group| BotServiceGroup {
                    id: group.id,
                    name: group.name,
                })
                .collect(),
            ..BotServiceGroupsResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn read_settings(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<BotSettingsResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload, |_| async move {
        let db = &state.app.db;
        let setting = settings_repo::get_settings(db).await;
        let services = repo::list_services(db, None, false).await?;
        Ok(BotSettingsResponse {
            settings: BotSettings {
                sale_mode: setting
                    .as_deref()
                    .is_none_or(|setting| setting.flag("bot_reseller_sale_mode")),
                min_start_balance: min_start_balance(state).await,
            },
            global_sale_mode: setting
                .as_deref()
                .is_some_and(|setting| setting.flag("sale_mode")),
            services_on_sale: services.iter().filter(|service| service.sale_enabled).count() as i64,
            ..BotSettingsResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn save_settings(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotSettingsSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let db = &state.app.db;
        let mut updates: Vec<(&str, Value)> = Vec::new();
        if let Some(sale_mode) = payload.settings.sale_mode {
            updates.push(("bot_reseller_sale_mode", sale_mode.into()));
        }
        if let Some(minimum) = payload.settings.min_start_balance {
            updates.push((MIN_START_KEY, minimum.into()));
        }
        if updates.is_empty() {
            return Ok(message(fa("api_common.nothing_to_save")));
        }
        match settings_repo::get_settings(db).await {
            None => {
                settings_repo::add_setting(db, &updates).await;
            }
            Some(current) => {
                settings_repo::update_setting(db, current.id, &updates).await;
            }
        }
        let detail = updates
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect::<serde_json::Map<_, _>>()
            .into();
        record(state, &actor, "bot_reseller.settings", None, Some(detail)).await;
        Ok(message(fa("api_bot_resellers.settings_saved")))
    })
    .await
    .map(Json)
}

async fn toggle_service(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotServiceToggleRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        if !repo::set_service_sale(&state.app.db, payload.id, payload.sale_enabled).await {
            return Ok(ActionResponse::failure(fa("api_bot_resellers.not_found")));
        }
        let detail = json!({ "sale_enabled": payload.sale_enabled });
        record(
            state,
            &actor,
            "bot_reseller.service_toggle",
            Some(payload.id),
            Some(detail),
        )
        .await;
        Ok(message(if payload.sale_enabled {
            fa("api_bot_resellers.sale_on")
        } else {
            fa("api_bot_resellers.sale_off")
        }))
    })
    .await
    .map(Json)
}

async fn save_service(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotServiceSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let auth = payload.auth.clone();
    panel::run(state, &caller, &auth, |actor| async move {
        let db = &state.app.db;
        if payload.group_ids.is_empty() {
            return Ok(ActionResponse::failure(fa("api_bot_resellers.group_required")));
        }
        if !queries::panel_names(db).await?.contains_key(&payload.panel_code) {
            return Ok(ActionResponse::failure(fa("api_bot_resellers.panel_not_found")));
        }
        let service_id = payload.id.filter(|id| *id != 0);
        if let Some(id) = service_id {
            let Some(current) = repo::get_service(db, id).await? else {
                return Ok(ActionResponse::failure(fa("api_bot_resellers.not_found")));
            };
            if current.panel_code != payload.panel_code {
                return Ok(ActionResponse::failure(fa("api_bot_resellers.panel_locked")));
            }
        }
        let description = payload
            .description
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        let values = vec![
            ("panel_code", payload.panel_code.into()),
            ("name", payload.name.trim().to_string().into()),
            ("description", description.into()),
            ("price_per_gb", payload.price_per_gb.into()),
            ("sale_enabled", payload.sale_enabled.into()),
            ("max_users", payload.max_users.into()),
            ("max_user_gb", payload.max_user_gb.into()),
            ("max_user_days", payload.max_user_days.into()),
        ];
        let Some(saved) = repo::save_service(db, service_id, &payload.group_ids, values).await else {
            return Ok(ActionResponse::failure(fa("api_bot_resellers.service_not_saved")));
        };
        let detail = json!({
            "id": payload.id,
            "panel_code": payload.panel_code,
            "name": payload.name,
            "description": payload.description,
            "group_ids": payload.group_ids,
            "price_per_gb": payload.price_per_gb,
            "sale_enabled": payload.sale_enabled,
            "max_users": payload.max_users,
            "max_user_gb": payload.max_user_gb,
            "max_user_days": payload.max_user_days,
        });
        record(
            state,
            &actor,
            "bot_reseller.service_save",
            Some(saved.id),
            Some(detail),
        )
        .await;
        Ok(message(fa("api_bot_resellers.service_saved")))
    })
    .await
    .map(Json)
}

async fn list_requests(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<BotRequestsResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload, |_| async move {
        let grants = repo::list_grants(&state.app.db, None, Some(GRANT_PENDING), None).await?;
        Ok(BotRequestsResponse {
            requests: grant_rows(state, &grants).await?,
            ..BotRequestsResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn approve_request(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotGrantApproveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let auth = payload.auth.clone();
    panel::run(state, &caller, &auth, |actor| async move {
        let outcome =
            core::approve_grant(state, payload.grant_id, actor.user_id, terms_of(&payload.terms)).await;
        act(
            state,
            &actor,
            "bot_reseller.approve",
            payload.grant_id,
            outcome,
            |_| fa("api_bot_resellers.request_approved").to_string(),
            Some(terms_json(&payload.terms)),
        )
        .await
    })
    .await
    .map(Json)
}

async fn reject_request(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotGrantRejectRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let auth = payload.auth.clone();
    panel::run(state, &caller, &auth, |actor| async move {
        let outcome =
            core::reject_grant(state, payload.grant_id, actor.user_id, payload.reason.as_deref()).await;
        act(
            state,
            &actor,
            "bot_reseller.reject",
            payload.grant_id,
            outcome,
            |_| fa("api_bot_resellers.request_rejected").to_string(),
            Some(json!({ "reason": payload.reason })),
        )
        .await
    })
    .await
    .map(Json)
}

async fn grant_manually(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotGrantManualRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let auth = payload.auth.clone();
    panel::run(state, &caller, &auth, |actor| async move {
        if queries::user_balances(&state.app.db, &[payload.telegram_id])
            .await?
            .is_empty()
        {
            return Ok(ActionResponse::failure(fa("api_bot_resellers.user_not_in_bot")));
        }
        let outcome = core::grant_manually(
            state,
            payload.telegram_id,
            payload.service_id,
            actor.user_id,
            terms_of(&payload.terms),
        )
        .await;
        let mut detail = Map::new();
        detail.insert("service_id".into(), payload.service_id.into());
        if let Value::Object(terms) = terms_json(&payload.terms) {
            detail.extend(terms);
        }
        act(
            state,
            &actor,
            "bot_reseller.grant",
            payload.telegram_id,
            outcome,
            |_| fa("api_bot_resellers.granted").to_string(),
            Some(Value::Object(detail)),
        )
        .await
    })
    .await
    .map(Json)
}

async fn update_grant_terms(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotGrantApproveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let auth = payload.auth.clone();
    panel::run(state, &caller, &auth, |actor| async move {
        let db = &state.app.db;
        let Some(grant) = repo::get_grant(db, payload.grant_id).await? else {
            return Ok(ActionResponse::failure(fa("api_bot_resellers.not_found")));
        };
        if !repo::update_grant(db, grant.id, terms_of(&payload.terms).columns()).await {
            return Ok(ActionResponse::failure(fa("api_bot_resellers.not_saved")));
        }
        record(
            state,
            &actor,
            "bot_reseller.terms",
            Some(grant.id),
            Some(terms_json(&payload.terms)),
        )
        .await;
        Ok(message(fa("api_bot_resellers.terms_saved")))
    })
    .await
    .map(Json)
}

async fn revoke_grant(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotGrantIdRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let outcome = core::revoke_grant(state, payload.grant_id, actor.user_id).await;
        act(
            state,
            &actor,
            "bot_reseller.revoke",
            payload.grant_id,
            outcome,
            |removed| fa_with("api_bot_resellers.service_revoked", &[("removed", &removed)]),
            None,
        )
        .await
    })
    .await
    .map(Json)
}

async fn list_resellers(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<BotResellersResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload, |_| async move {
        let resellers = repo::list_resellers(&state.app.db, None).await?;
        Ok(BotResellersResponse {
            resellers: reseller_rows(state, &resellers).await?,
            ..BotResellersResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn reseller_detail(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotResellerIdRequest>,
) -> ApiResult<Json<BotResellerDetailResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |_| async move {
        let ctx: &Ctx = state;
        let db = &ctx.app.db;
        let Some(reseller) = repo::get_reseller(db, payload.id).await? else {
            return Ok(BotResellerDetailResponse::failure(fa(
                "api_bot_resellers.not_found",
            )));
        };
        let grants = repo::list_grants(db, Some(reseller.id), None, None).await?;
        let service_ids: Vec<i64> = grants.iter().map(|grant| grant.service_id).collect();
        let services = repo::get_services(db, &service_ids).await?;
        let prices = prices_for(ctx, reseller.id).await?;
        let users = repo::list_users(db, reseller.id, None).await?;
        let row = reseller_rows(ctx, std::slice::from_ref(&reseller))
            .await?
            .into_iter()
            .next();
        Ok(BotResellerDetailResponse {
            reseller: row,
            grants: grant_rows(ctx, &grants).await?,
            users: users
                .iter()
                .map(|user| BotResellerUserRow {
                    id: user.id,
                    name: user.display_name.clone(),
                    username: user.username.clone(),
                    service_name: services
                        .get(&user.service_id)
                        .map_or_else(|| "-".to_string(), |service| service.name.clone()),
                    disabled_by: user.disabled_by.clone(),
                    billed_bytes: user.baseline_bytes,
                    cost: user_cost(user, prices.get(&user.service_id).copied().unwrap_or(0.0)),
                    note: user.note.clone(),
                    created_at: user.created_at,
                })
                .collect(),
            ..BotResellerDetailResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn suspend_reseller(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotResellerIdRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let outcome = core::suspend(state, payload.id).await;
        act(
            state,
            &actor,
            "bot_reseller.suspend",
            payload.id,
            outcome,
            |count| fa_with("api_bot_resellers.suspended", &[("count", &count)]),
            None,
        )
        .await
    })
    .await
    .map(Json)
}

async fn unsuspend_reseller(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotResellerIdRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let outcome = core::unsuspend(state, payload.id).await;
        act(
            state,
            &actor,
            "bot_reseller.unsuspend",
            payload.id,
            outcome,
            |count| fa_with("api_bot_resellers.unsuspended", &[("count", &count)]),
            None,
        )
        .await
    })
    .await
    .map(Json)
}

async fn set_reseller_naming(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotResellerNamingRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let auth = payload.auth.clone();
    panel::run(state, &caller, &auth, |actor| async move {
        let outcome = core::set_naming(
            state,
            payload.id,
            &payload.username_prefix,
            &payload.username_suffix,
        )
        .await;
        act(
            state,
            &actor,
            "bot_reseller.naming",
            payload.id,
            outcome,
            |_| fa("api_bot_resellers.naming_saved").to_string(),
            Some(json!({ "prefix": payload.username_prefix, "suffix": payload.username_suffix })),
        )
        .await
    })
    .await
    .map(Json)
}

async fn delete_reseller_user(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<BotResellerUserIdRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let db = &state.app.db;
        let user = repo::get_user(db, payload.user_id).await?;
        let Some(user) = user.filter(|user| user.deleted_at.is_none()) else {
            return Ok(ActionResponse::failure(fa("api_bot_resellers.not_found")));
        };
        let Some(reseller) = repo::get_reseller(db, user.reseller_id).await? else {
            return Ok(ActionResponse::failure(fa("api_bot_resellers.not_found")));
        };
        let outcome = core::delete_user_by_admin(state, &reseller, &user).await;
        act(
            state,
            &actor,
            "bot_reseller.user_delete",
            user.id,
            outcome,
            |_| fa("api_bot_resellers.user_deleted").to_string(),
            Some(json!({ "username": user.username })),
        )
        .await
    })
    .await
    .map(Json)
}
