use pgb_core::i18n::{fa, fa_with};
use std::future::Future;

use axum::extract::State;
use indexmap::IndexMap;
use pgb_domain::format::conversions::gigabytes_to_bytes;
use pgb_domain::models::{ResellerAccount, ResellerEvent, ResellerPlan};
use pgb_domain::pyfmt::{py_round_ndigits, py_slice, py_strip};
use pgb_domain::repo::{reseller_accounts, reseller_events, reseller_plans, settings as settings_repo};
use pgb_services::Ctx;
use pgb_services::reseller::accounts::grace_seconds;
use pgb_services::reseller::runway::estimate_runway;
use serde_json::{Map, Value, json};

use crate::auth::panel::{self, PanelActor};
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, PanelRequest, page_meta};
use crate::models::panel::resellers::{
    PanelPanelOption, PanelResellerChangePlanRequest, PanelResellerCodeRequest,
    PanelResellerDataLimitRequest, PanelResellerDeleteRequest, PanelResellerDetailRequest,
    PanelResellerDetailResponse, PanelResellerEventRow, PanelResellerExtendRequest, PanelResellerLive,
    PanelResellerMaxUsersRequest, PanelResellerPasswordResponse, PanelResellerPlanBrief,
    PanelResellerPlanDeleteRequest, PanelResellerPlanRow, PanelResellerPlanSaveRequest,
    PanelResellerPlansResponse, PanelResellerRenewRequest, PanelResellerRole, PanelResellerRolesRequest,
    PanelResellerRolesResponse, PanelResellerRow, PanelResellerSnapshotRow, PanelResellerUpdateRequest,
    PanelResellerUsageCapRequest, PanelResellersRequest, PanelResellersResponse, RESELLER_STATUSES,
};
use crate::panel_ops::resellers::accounts::{self};
use crate::panel_ops::resellers::ledger::{LedgerEntry, describe_charges};
use crate::panel_ops::resellers::plan_rules::plan_features;
use crate::panel_ops::resellers::{audit, forms, mutations, queries};
use crate::response::Failure;
use crate::routing::Router;
use crate::state::ApiState;
use crate::{ApiResult, Json};
use pgb_services::panels::roles::{PanelRole, fetch_panel_roles};
use pgb_services::reseller::admin_tools::{self, ADMIN_LOCKED_STATUS, Outcome};
use pgb_services::reseller::plan_changes::notify_plan_rate_change;
use pgb_services::reseller::plan_rules::{Need, PAYG_MODES, USAGE, plan_rate, rule_for};
use pgb_services::reseller::plan_validation::{
    ADDON_PRICE_FIELDS, ALL_MODES, CREATABLE_MODES, LIVE_RATE_MODES, normalize_plan, validate_plan,
};

const GB: f64 = 1_073_741_824.0;

const ACTION_PAUSE: &str = "pause";
const ACTION_RESUME: &str = "resume";
const ACTION_PASSWORD: &str = "password";
const ACTION_RENEW: &str = "renew";
const ACTION_EXTEND: &str = "extend";
const ACTION_USAGE_CAP: &str = "usage_cap";
const ACTION_MAX_USERS: &str = "max_users";
const ACTION_DELETE: &str = "delete";
const ACTION_DATA_LIMIT: &str = "data_limit";
const ACTION_CHANGE_PLAN: &str = "change_plan";
const ACTION_RESYNC: &str = "resync";
const ACTION_FORGIVE_USAGE: &str = "forgive_usage";

pub fn router() -> Router {
    Router::new()
        .post("/panel/resellers", list_resellers)
        .post("/panel/resellers/detail", reseller_detail)
        .post("/panel/resellers/update", update_reseller)
        .post("/panel/resellers/pause", pause_reseller)
        .post("/panel/resellers/resume", resume_reseller)
        .post("/panel/resellers/password", reveal_reseller_password)
        .post("/panel/resellers/password/reset", reset_reseller_password)
        .post("/panel/resellers/renew", renew_reseller)
        .post("/panel/resellers/extend", extend_reseller)
        .post("/panel/resellers/usage-cap", set_reseller_cap)
        .post("/panel/resellers/max-users", set_reseller_max_users)
        .post("/panel/resellers/data-limit", set_reseller_data_limit)
        .post("/panel/resellers/change-plan", change_reseller_plan)
        .post("/panel/resellers/resync", resync_reseller)
        .post("/panel/resellers/forgive-usage", forgive_reseller_usage)
        .post("/panel/resellers/delete", delete_reseller)
        .post("/panel/reseller-plans", list_reseller_plans)
        .post("/panel/reseller-plans/roles", list_panel_roles)
        .post("/panel/reseller-plans/save", save_reseller_plan)
        .post("/panel/reseller-plans/delete", delete_reseller_plan)
}

pub fn reseller_row(account: &ResellerAccount, panels: &IndexMap<i64, String>) -> PanelResellerRow {
    PanelResellerRow {
        code: account.code,
        telegram_id: Some(account.telegram_id),
        username: Some(account.username.clone()),
        panel_code: Some(account.panel_code),
        panel: panels.get(&account.panel_code).cloned(),
        panel_admin_id: account.panel_admin_id,
        plan_id: account.plan_id,
        pricing_mode: account.pricing_mode.clone(),
        purchased_volume: account.purchased_volume,
        data_limit: account.data_limit,
        usage_cap_bytes: account.usage_cap_bytes,
        max_users: account.max_users,
        extra_users: account.extra_users,
        createtime: account.createtime,
        expiration_time: account.expiration_time,
        status: account.status.clone(),
    }
}

pub fn snapshot_row(entry: &LedgerEntry, account: Option<&ResellerAccount>) -> PanelResellerSnapshotRow {
    PanelResellerSnapshotRow {
        id: entry.id,
        account_code: Some(entry.account_code),
        username: account.map(|account| account.username.clone()),
        telegram_id: account.map(|account| account.telegram_id),
        kind: entry.kind.to_string(),
        used_traffic: entry.panel_counter,
        used_bytes: entry.used_bytes,
        billed_amount: entry.amount,
        billed_minutes: entry.minutes,
        unit_price: entry.unit_price.map(|price| py_round_ndigits(price, 2)),
        rate_estimated: entry.rate_estimated,
        period_start: entry.period_start,
        snapshot_at: Some(entry.charged_at),
        is_debt: entry.is_debt,
    }
}

pub fn event_row(event: &ResellerEvent) -> PanelResellerEventRow {
    PanelResellerEventRow {
        id: event.id,
        kind: event.kind.clone(),
        title: event.title.clone(),
        account_code: event.account_code,
        telegram_id: event.telegram_id,
        actor_id: event.actor_id,
        actor_role: event.actor_role.clone(),
        data: reseller_events::load_data(event),
        created_at: event.created_at,
    }
}

fn plan_brief(plan: &ResellerPlan) -> PanelResellerPlanBrief {
    let text = plan.display_button_text.as_deref().unwrap_or("");
    let first_line = py_strip(text).split('\n').next().unwrap_or("");
    let name = py_slice(first_line, 40);
    PanelResellerPlanBrief {
        id: plan.id,
        pricing_mode: plan.pricing_mode.clone(),
        name: (!name.is_empty()).then(|| name.to_string()),
        rate: plan_rate(plan),
        enable: plan.enable,
        duration: plan.duration,
        data_limit_gb: py_round_ndigits(plan.data_limit as f64 / GB, 2),
        max_users: plan.max_users,
    }
}

fn admin_actions(account: &ResellerAccount) -> Vec<String> {
    let rule = rule_for(Some(&account.pricing_mode));
    let mut actions = vec![ACTION_PASSWORD, ACTION_MAX_USERS, ACTION_RESYNC, ACTION_DELETE];
    if account.status == "paused" || account.status == ADMIN_LOCKED_STATUS {
        actions.push(ACTION_RESUME);
    } else if account.status != "expired" {
        actions.push(ACTION_PAUSE);
    }
    let has_plan = account.plan_id.is_some_and(|id| id != 0);
    if rule.renewable && has_plan {
        actions.push(ACTION_RENEW);
    }
    if account.expiration_time.is_some_and(|v| v != 0) {
        actions.push(ACTION_EXTEND);
    }
    if account.pricing_mode == USAGE {
        actions.push(ACTION_USAGE_CAP);
        actions.push(ACTION_FORGIVE_USAGE);
    }
    if rule.volume != Need::None {
        actions.push(ACTION_DATA_LIMIT);
    }
    if has_plan {
        actions.push(ACTION_CHANGE_PLAN);
    }
    actions.into_iter().map(str::to_string).collect()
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

fn creatable_modes() -> Vec<String> {
    CREATABLE_MODES.iter().map(|mode| mode.to_string()).collect()
}

async fn record(state: &ApiState, actor: &PanelActor, action: &str, code: i64, detail: Option<Value>) {
    let detail = match detail {
        Some(Value::Object(map)) => Some(map),
        _ => None,
    };
    audit::record(
        &state.app.db,
        actor,
        action,
        Some("reseller"),
        Some(code.to_string()),
        detail,
    )
    .await;
}

fn result(ok: bool, message: String) -> ActionResponse {
    if ok {
        ActionResponse {
            message: Some(message),
            ..ActionResponse::default()
        }
    } else {
        ActionResponse::failure(message)
    }
}

fn fail<T: Failure>(message: &str) -> anyhow::Result<T> {
    Ok(T::failure(message))
}

async fn account_action<F, Fut>(
    state: &ApiState,
    actor: &PanelActor,
    code: i64,
    audit_action: &str,
    detail: Option<Value>,
    action: F,
) -> anyhow::Result<ActionResponse>
where
    F: FnOnce(ResellerAccount) -> Fut,
    Fut: Future<Output = Outcome>,
{
    let Some(account) = queries::get_reseller(&state.app.db, code).await? else {
        return fail(fa("api_resellers.account_not_found"));
    };
    let (ok, message) = action(account).await?;
    if ok {
        record(state, actor, audit_action, code, detail).await;
    }
    Ok(result(ok, message))
}

async fn list_resellers(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellersRequest>,
) -> ApiResult<Json<PanelResellersResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |_| async move {
        let db = &state.app.db;
        let status = if RESELLER_STATUSES.contains(&payload.status.as_str()) {
            payload.status.as_str()
        } else {
            ""
        };
        let mode = if ALL_MODES.contains(&payload.pricing_mode.as_str()) {
            payload.pricing_mode.as_str()
        } else {
            ""
        };
        let (rows, total) = queries::list_resellers(
            db,
            queries::ResellerFilter {
                status,
                q: py_strip(&payload.q),
                panel_code: payload.panel_code,
                pricing_mode: mode,
                page: payload.page,
                per_page: payload.limit,
            },
        )
        .await?;
        let panels = queries::panel_names(db).await?;
        Ok(PanelResellersResponse {
            resellers: rows
                .iter()
                .map(|account| reseller_row(account, &panels))
                .collect(),
            panels: panel_options(&panels),
            pricing_modes: creatable_modes(),
            meta: page_meta(total, payload.page, payload.limit),
            ..PanelResellersResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn reseller_detail(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerDetailRequest>,
) -> ApiResult<Json<PanelResellerDetailResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |_| async move {
        let ctx: &Ctx = state;
        let db = &ctx.app.db;
        let Some(account) = queries::get_reseller(db, payload.code).await? else {
            return fail(fa("api_resellers.account_not_found"));
        };
        let panels = queries::panel_names(db).await?;
        let snapshots = queries::reseller_snapshots(db, payload.code).await?;
        let (events, _) = reseller_events::list_events(db, Some(payload.code), None, None, 20, 0).await;
        let entries = describe_charges(db, &snapshots).await;
        let mut response = PanelResellerDetailResponse {
            reseller: Some(reseller_row(&account, &panels)),
            actions: admin_actions(&account),
            snapshots: entries
                .iter()
                .map(|entry| snapshot_row(entry, Some(&account)))
                .collect(),
            events: events.iter().map(event_row).collect(),
            ..PanelResellerDetailResponse::default()
        };

        let plan = match accounts::load_account_live_info(ctx, &account).await {
            Ok(info) => {
                response.live = Some(PanelResellerLive {
                    used_traffic: info.used_traffic,
                    data_limit: info.data_limit,
                    total_users: info.total_users,
                    admin_status: info.admin_status,
                    login_url: info.login_url,
                });
                response.balance = info.balance;
                response.billed_total = info.billed_total;
                response.grace_days_left = info.grace_days_left;
                info.plan
            }
            Err(err) => {
                tracing::warn!("reseller detail live info failed code={}: {err}", account.code);
                response.live_error = Some(fa("api_resellers.live_info_failed").into());
                match account.plan_id.filter(|id| *id != 0) {
                    Some(plan_id) => reseller_plans::get_plan(db, plan_id).await,
                    None => None,
                }
            }
        };
        if let Some(plan) = &plan {
            response.plan = Some(plan_brief(plan));
            response.plan_features = Some(plan_features(plan));
        }

        if PAYG_MODES.contains(&account.pricing_mode.as_str()) {
            if response.balance.is_none() {
                let balances = queries::user_balances(db, &[account.telegram_id]).await?;
                response.balance = Some(balances.get(&account.telegram_id).copied().unwrap_or(0));
            }
            let user_accounts = reseller_accounts::get_accounts_by_user(db, account.telegram_id).await;
            let runway = estimate_runway(ctx, response.balance.unwrap_or(0), &user_accounts).await;
            response.runway_hours = runway.hours_left;
        }

        if account.expiration_time.is_some_and(|v| v != 0) {
            let settings = settings_repo::get_settings(db).await;
            response.grace_days = Some(grace_seconds(settings.as_deref()) / 86400);
        }

        let account_plan_id = account.plan_id.unwrap_or(0);
        if let Some(plan) = &plan
            && rule_for(Some(&account.pricing_mode)).renewable
            && plan.id == account_plan_id
        {
            response.renew_plans = vec![plan_brief(plan)];
        }
        if account_plan_id != 0 {
            response.change_plans = reseller_plans::get_all_plans(db, Some(account.panel_code), false)
                .await
                .iter()
                .filter(|item| item.pricing_mode == account.pricing_mode && item.id != account_plan_id)
                .map(plan_brief)
                .collect();
        }
        Ok(response)
    })
    .await
    .map(Json)
}

async fn update_reseller(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerUpdateRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let ctx: &Ctx = state;
        let db = &ctx.app.db;
        let code = payload.code;
        let Some(mut account) = queries::get_reseller(db, code).await? else {
            return fail(fa("api_resellers.account_not_found"));
        };
        let mut messages: Vec<String> = Vec::new();

        macro_rules! step {
            ($outcome:expr) => {{
                let (ok, message) = $outcome?;
                if !ok {
                    return fail(&message);
                }
                messages.push(message);
                if let Some(fresh) = queries::get_reseller(db, code).await? {
                    account = fresh;
                }
            }};
        }

        if let Some(status) = payload.status.as_deref().filter(|status| !status.is_empty())
            && status != account.status
        {
            match status {
                "active" => {
                    if account.status == "expired" {
                        return fail(fa("api_resellers.renew_to_activate"));
                    }
                    step!(admin_tools::resume_account_by_admin(ctx, &account, actor.user_id).await);
                }
                "paused" | "suspended" | ADMIN_LOCKED_STATUS => {
                    step!(admin_tools::pause_account_by_admin(ctx, &account, actor.user_id).await);
                }
                _ => return fail(fa("api_resellers.status_not_manual")),
            }
        }

        if account.pricing_mode == "usage" {
            let wanted_cap = payload
                .usage_cap_gb
                .filter(|gb| *gb != 0.0)
                .map_or(0, gigabytes_to_bytes);
            let current_cap = account.usage_cap_bytes.unwrap_or(0);
            if (wanted_cap != 0) != (current_cap != 0)
                || (wanted_cap - current_cap).abs() >= (GB as i64) / 100
            {
                step!(
                    admin_tools::set_reseller_usage_cap_by_admin(
                        ctx,
                        &account,
                        payload.usage_cap_gb,
                        actor.user_id
                    )
                    .await
                );
            }
        }

        if payload.max_users != account.max_users.unwrap_or(0) {
            step!(admin_tools::set_max_users_by_admin(ctx, &account, payload.max_users, actor.user_id).await);
        }

        if payload.extend_days != 0 {
            let (ok, message) =
                admin_tools::extend_account_by_admin(ctx, &account, payload.extend_days, actor.user_id)
                    .await?;
            if !ok {
                return fail(&message);
            }
            messages.push(message);
        }

        if messages.is_empty() {
            return Ok(result(true, fa("api_common.nothing_to_save").into()));
        }
        let detail = json!({
            "code": payload.code,
            "status": payload.status,
            "usage_cap_gb": payload.usage_cap_gb,
            "max_users": payload.max_users,
            "extend_days": payload.extend_days,
        });
        record(state, &actor, "reseller_update", code, Some(detail)).await;
        Ok(result(true, messages.join(" ")))
    })
    .await
    .map(Json)
}

async fn pause_reseller(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerCodeRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let actor_id = actor.user_id;
        account_action(
            state,
            &actor,
            payload.code,
            "reseller_pause",
            None,
            |account| async move { admin_tools::pause_account_by_admin(state, &account, actor_id).await },
        )
        .await
    })
    .await
    .map(Json)
}

async fn resume_reseller(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerCodeRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let actor_id = actor.user_id;
        account_action(
            state,
            &actor,
            payload.code,
            "reseller_resume",
            None,
            |account| async move { admin_tools::resume_account_by_admin(state, &account, actor_id).await },
        )
        .await
    })
    .await
    .map(Json)
}

async fn reveal_reseller_password(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerCodeRequest>,
) -> ApiResult<Json<PanelResellerPasswordResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let Some(account) = queries::get_reseller(&state.app.db, payload.code).await? else {
            return fail(fa("api_resellers.account_not_found"));
        };
        let password = match accounts::reveal_password(&account) {
            Ok(password) => password,
            Err(err) => {
                tracing::error!("reseller password decrypt failed code={}: {err}", account.code);
                return fail(fa("api_resellers.password_unreadable"));
            }
        };
        record(state, &actor, "reseller_password_view", payload.code, None).await;
        Ok(PanelResellerPasswordResponse {
            password: Some(password),
            ..PanelResellerPasswordResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn reset_reseller_password(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerCodeRequest>,
) -> ApiResult<Json<PanelResellerPasswordResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let Some(account) = queries::get_reseller(&state.app.db, payload.code).await? else {
            return fail(fa("api_resellers.account_not_found"));
        };
        let (ok, message, password) =
            admin_tools::reset_password_by_admin(state, &account, actor.user_id).await?;
        if !ok {
            return fail(&message);
        }
        record(state, &actor, "reseller_password_reset", payload.code, None).await;
        Ok(PanelResellerPasswordResponse {
            message: Some(message),
            password,
            ..PanelResellerPasswordResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn renew_reseller(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerRenewRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let ctx: &Ctx = state;
        let Some(account) = queries::get_reseller(&ctx.app.db, payload.code).await? else {
            return fail(fa("api_resellers.account_not_found"));
        };
        let (ok, message) = admin_tools::renew_reseller_account_by_admin(
            ctx,
            account.code,
            payload.plan_id,
            account.telegram_id,
            actor.user_id,
        )
        .await?;
        if ok {
            let detail = json!({ "plan_id": payload.plan_id });
            record(state, &actor, "reseller_renew", payload.code, Some(detail)).await;
        }
        Ok(result(ok, message))
    })
    .await
    .map(Json)
}

async fn extend_reseller(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerExtendRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let (actor_id, days) = (actor.user_id, payload.days);
        let detail = json!({ "days": days });
        account_action(
            state,
            &actor,
            payload.code,
            "reseller_extend",
            Some(detail),
            |account| async move {
                admin_tools::extend_account_by_admin(state, &account, days, actor_id).await
            },
        )
        .await
    })
    .await
    .map(Json)
}

async fn set_reseller_cap(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerUsageCapRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let (actor_id, gigabytes) = (actor.user_id, payload.usage_cap_gb);
        let detail = json!({ "usage_cap_gb": gigabytes });
        account_action(
            state,
            &actor,
            payload.code,
            "reseller_usage_cap",
            Some(detail),
            |account| async move {
                admin_tools::set_reseller_usage_cap_by_admin(state, &account, gigabytes, actor_id).await
            },
        )
        .await
    })
    .await
    .map(Json)
}

async fn set_reseller_max_users(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerMaxUsersRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let (actor_id, max_users) = (actor.user_id, payload.max_users);
        let detail = json!({ "max_users": max_users });
        account_action(
            state,
            &actor,
            payload.code,
            "reseller_max_users",
            Some(detail),
            |account| async move {
                admin_tools::set_max_users_by_admin(state, &account, max_users, actor_id).await
            },
        )
        .await
    })
    .await
    .map(Json)
}

async fn set_reseller_data_limit(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerDataLimitRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        if payload.set_gb.is_none() == payload.add_gb.is_none() {
            return fail(fa("api_resellers.traffic_value_required"));
        }
        let (actor_id, set_gb, add_gb) = (actor.user_id, payload.set_gb, payload.add_gb);
        let detail = json!({ "set_gb": set_gb, "add_gb": add_gb });
        account_action(
            state,
            &actor,
            payload.code,
            "reseller_data_limit",
            Some(detail),
            |account| async move {
                admin_tools::set_data_limit_by_admin(state, &account, set_gb, add_gb, actor_id).await
            },
        )
        .await
    })
    .await
    .map(Json)
}

async fn change_reseller_plan(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerChangePlanRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let Some(account) = queries::get_reseller(&state.app.db, payload.code).await? else {
            return fail(fa("api_resellers.account_not_found"));
        };
        let old_plan_id = account.plan_id;
        let (ok, message) =
            admin_tools::change_plan_by_admin(state, &account, payload.plan_id, actor.user_id).await?;
        if ok && payload.plan_id != old_plan_id.unwrap_or(0) {
            let detail = json!({ "plan_before": old_plan_id, "plan_after": payload.plan_id });
            record(state, &actor, "reseller_change_plan", payload.code, Some(detail)).await;
        }
        Ok(result(ok, message))
    })
    .await
    .map(Json)
}

async fn resync_reseller(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerCodeRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let actor_id = actor.user_id;
        account_action(
            state,
            &actor,
            payload.code,
            "reseller_resync",
            None,
            |account| async move { admin_tools::resync_with_panel(state, &account, actor_id).await },
        )
        .await
    })
    .await
    .map(Json)
}

async fn forgive_reseller_usage(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerCodeRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let actor_id = actor.user_id;
        account_action(
            state,
            &actor,
            payload.code,
            "reseller_forgive_usage",
            None,
            |account| async move { admin_tools::forgive_unbilled_usage(state, &account, actor_id).await },
        )
        .await
    })
    .await
    .map(Json)
}

async fn delete_reseller(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerDeleteRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let Some(account) = queries::get_reseller(&state.app.db, payload.code).await? else {
            return fail(fa("api_resellers.account_not_found"));
        };
        if !accounts::delete_confirmation_matches(&account, &payload.confirm_username) {
            return fail(fa("api_resellers.delete_confirm_mismatch"));
        }
        let (ok, message) = admin_tools::delete_account_by_admin(state, &account, actor.user_id).await?;
        if ok {
            let detail = json!({ "username": account.username });
            record(state, &actor, "reseller_delete", payload.code, Some(detail)).await;
        }
        Ok(result(ok, message.replace('`', "")))
    })
    .await
    .map(Json)
}

async fn list_reseller_plans(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelResellerPlansResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload, |_| async move {
        let db = &state.app.db;
        let plans = queries::list_reseller_plans(db).await?;
        let panels = queries::panel_names(db).await?;
        let linked = queries::reseller_plan_link_counts(db).await?;
        Ok(PanelResellerPlansResponse {
            plans: plans
                .iter()
                .map(|plan| PanelResellerPlanRow {
                    id: plan.id,
                    panel_code: plan.panel_code,
                    panel: panels.get(&plan.panel_code).cloned(),
                    pricing_mode: plan.pricing_mode.clone(),
                    price: plan.price,
                    unit_price: plan.unit_price,
                    min_volume: plan.min_volume,
                    max_volume: plan.max_volume,
                    volume_step: if plan.volume_step != 0.0 {
                        plan.volume_step
                    } else {
                        1.0
                    },
                    data_limit_gb: py_round_ndigits(plan.data_limit as f64 / GB, 2),
                    max_users: plan.max_users,
                    duration: plan.duration,
                    role_id: plan.role_id,
                    role_name: plan.role_name.clone(),
                    enable: plan.enable,
                    display_button_text: plan.display_button_text.clone(),
                    button_style: plan.button_style.clone(),
                    button_icon: plan.button_icon,
                    linked_accounts: linked.get(&plan.id).copied().unwrap_or(0),
                    addon_day_price: plan.addon_day_price,
                    addon_gb_price: plan.addon_gb_price,
                    addon_user_price: plan.addon_user_price,
                    features: plan_features(plan),
                })
                .collect(),
            panels: panel_options(&panels),
            pricing_modes: creatable_modes(),
            ..PanelResellerPlansResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn panel_roles(ctx: &Ctx, panel_code: i64) -> anyhow::Result<(Vec<PanelRole>, Option<String>)> {
    let Some(panel) = queries::get_panel(&ctx.app.db, panel_code).await? else {
        return Ok((Vec::new(), Some(fa("api_common.panel_code_not_found").into())));
    };
    let (roles, error) = fetch_panel_roles(ctx, &panel).await?;
    let assignable: Vec<PanelRole> = roles
        .iter()
        .filter(|role| !role.is_owner)
        .map(|role| PanelRole {
            id: role.id,
            name: role.name.clone(),
            is_owner: role.is_owner,
        })
        .collect();
    Ok((if assignable.is_empty() { roles } else { assignable }, error))
}

async fn list_panel_roles(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerRolesRequest>,
) -> ApiResult<Json<PanelResellerRolesResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |_| async move {
        let (roles, error) = panel_roles(state, payload.panel_code).await?;
        if let Some(error) = error.filter(|error| !error.is_empty()) {
            return fail(&error);
        }
        Ok(PanelResellerRolesResponse {
            roles: roles
                .into_iter()
                .map(|role| PanelResellerRole {
                    id: role.id,
                    name: role.name,
                })
                .collect(),
            ..PanelResellerRolesResponse::default()
        })
    })
    .await
    .map(Json)
}

fn addon_value(payload: &PanelResellerPlanSaveRequest, field: &str) -> Option<f64> {
    match field {
        "addon_day_price" => payload.addon_day_price,
        "addon_gb_price" => payload.addon_gb_price,
        _ => payload.addon_user_price,
    }
}

fn stored_addon(plan: &ResellerPlan, field: &str) -> f64 {
    match field {
        "addon_day_price" => plan.addon_day_price,
        "addon_gb_price" => plan.addon_gb_price,
        _ => plan.addon_user_price,
    }
}

fn plan_values(
    payload: &PanelResellerPlanSaveRequest,
    existing: Option<&ResellerPlan>,
) -> Map<String, Value> {
    let mut values = Map::new();
    values.insert("pricing_mode".into(), payload.pricing_mode.clone().into());
    values.insert("price".into(), payload.price.into());
    values.insert("unit_price".into(), payload.unit_price.into());
    values.insert("min_volume".into(), payload.min_volume.into());
    values.insert("max_volume".into(), payload.max_volume.into());
    values.insert("volume_step".into(), payload.volume_step.into());
    values.insert("max_users".into(), payload.max_users.into());
    values.insert("duration".into(), payload.duration.into());
    let data_limit = match payload.data_limit_gb {
        Some(gb) if gb != 0.0 => gigabytes_to_bytes(gb),
        Some(_) => 0,
        None => existing.map_or(0, |plan| plan.data_limit),
    };
    values.insert("data_limit".into(), data_limit.into());
    for (_, field) in ADDON_PRICE_FIELDS {
        let value = match (addon_value(payload, field), existing) {
            (Some(sent), _) => sent,
            (None, None) => 0.0,
            (None, Some(plan)) => stored_addon(plan, field),
        };
        values.insert(field.into(), value.into());
    }
    values
}

fn schedule_rate_notice(ctx: Ctx, plan: ResellerPlan, old_rate: f64, new_rate: f64, actor_id: i64) {
    tokio::spawn(async move {
        if let Err(err) = notify_plan_rate_change(&ctx, &plan, old_rate, new_rate, actor_id).await {
            tracing::error!("plan rate notice failed plan={}: {err:#}", plan.id);
        }
    });
}

async fn save_reseller_plan(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerPlanSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let auth = payload.auth.clone();
    panel::run(state, &caller, &auth, |actor| async move {
        let ctx: &Ctx = state;
        let db = &ctx.app.db;
        let panels = queries::panel_names(db).await?;
        if !panels.contains_key(&payload.panel_code) {
            return fail(fa("api_common.panel_code_not_found"));
        }
        let existing = match payload.plan_id {
            Some(plan_id) => match queries::get_reseller_plan(db, plan_id).await? {
                Some(plan) => Some(plan),
                None => return fail(fa("api_common.plan_id_not_found")),
            },
            None => None,
        };
        let values = plan_values(&payload, existing.as_ref());
        if let Some(error) = validate_plan(&values, existing.as_ref().map(|plan| plan.pricing_mode.as_str()))
        {
            return fail(&error);
        }
        let plan_values = normalize_plan(&values);
        let Ok(icon) = forms::parse_icon(&payload.button_icon) else {
            return fail(fa("api_common.bad_emoji_id"));
        };

        if let (Some(existing), Some(plan_id)) = (&existing, payload.plan_id) {
            let linked = queries::count_accounts_by_plan(db, plan_id).await?;
            if linked != 0
                && (payload.pricing_mode != existing.pricing_mode
                    || payload.panel_code != existing.panel_code)
            {
                return fail(&fa_with("api_resellers.plan_linked", &[("linked", &linked)]));
            }
        }

        let unchanged_role = existing
            .as_ref()
            .is_some_and(|plan| payload.role_id == plan.role_id && payload.panel_code == plan.panel_code);
        let mut role_name = if unchanged_role {
            existing.as_ref().and_then(|plan| plan.role_name.clone())
        } else {
            None
        };
        let (roles, roles_error) = panel_roles(ctx, payload.panel_code).await?;
        if !roles.is_empty() {
            let Some(role) = roles.iter().find(|role| role.id == payload.role_id) else {
                return fail(fa("api_resellers.role_not_found"));
            };
            role_name = Some(role.name.clone());
        } else if !unchanged_role {
            return Ok(ActionResponse {
                ok: false,
                error: roles_error,
                ..ActionResponse::default()
            });
        }

        let mut row = plan_values.clone();
        row.insert("panel_code".into(), payload.panel_code.into());
        row.insert("role_id".into(), payload.role_id.into());
        row.insert("role_name".into(), role_name.into());
        row.insert("enable".into(), payload.enable.into());
        let text = py_strip(&payload.display_button_text);
        row.insert(
            "display_button_text".into(),
            (!text.is_empty()).then(|| text.to_string()).into(),
        );
        row.insert(
            "button_style".into(),
            forms::parse_style(&payload.button_style).into(),
        );
        row.insert("button_icon".into(), icon.into());

        mutations::upsert_reseller_plan(db, &actor, payload.plan_id, row).await?;

        let new_rate = plan_values
            .get("unit_price")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        if let Some(existing) = existing
            && payload.notify_resellers
            && LIVE_RATE_MODES.contains(&existing.pricing_mode.as_str())
            && payload.pricing_mode == existing.pricing_mode
            && existing.unit_price.trunc() as i64 != new_rate.trunc() as i64
        {
            let old_rate = existing.unit_price;
            schedule_rate_notice(ctx.clone(), existing, old_rate, new_rate, actor.user_id);
        }
        Ok(result(
            true,
            if payload.plan_id.is_some() {
                fa("api_resellers.plan_saved")
            } else {
                fa("api_resellers.plan_added")
            }
            .into(),
        ))
    })
    .await
    .map(Json)
}

async fn delete_reseller_plan(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerPlanDeleteRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let db = &state.app.db;
        let linked = queries::count_accounts_by_plan(db, payload.plan_id).await?;
        if linked != 0 {
            return fail(&fa_with("api_resellers.plan_in_use", &[("linked", &linked)]));
        }
        if !mutations::delete_reseller_plan(db, &actor, payload.plan_id).await? {
            return fail(fa("api_common.plan_id_not_found"));
        }
        Ok(result(true, fa("api_resellers.plan_deleted").into()))
    })
    .await
    .map(Json)
}
