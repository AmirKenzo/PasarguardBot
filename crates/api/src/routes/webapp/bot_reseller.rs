use pgb_core::i18n::fa;
use std::collections::HashMap;
use std::future::Future;

use axum::extract::State;
use pgb_core::time::now_secs;
use pgb_domain::models::BotResellerUser;
use pgb_domain::models::consts::bot_reseller::GRANT_PENDING;
use pgb_domain::pyfmt::{py_round, py_round_ndigits};
use pgb_domain::repo::bot_reseller as repo;
use pgb_panel::models::UserResponse;
use pgb_services::bot_reseller::core::{grant_terms, min_start_balance, start_short};
use pgb_services::bot_reseller::panel::{fetch_users, is_same_user};
use pgb_services::bot_reseller::requests;
use pgb_services::bot_reseller::users::{
    self as core, ResellerContext, ResellerError, ResellerResult, affix_value,
};
use pgb_services::panels::load_panel;
use pgb_services::users::locks::{acquire_user_lock, release_user_lock};

use super::GENERIC_ERROR;
use crate::auth::webapp::{AuthError, authenticate_user};
use crate::extract::{Body, Caller};
use crate::models::webapp::bot_reseller::{
    BotResellerCreateRequest, BotResellerEditRequest, BotResellerExtendRequest, BotResellerOfferItem,
    BotResellerOffersResponse, BotResellerOk, BotResellerRenewAlertsRequest, BotResellerServiceItem,
    BotResellerServiceRequest, BotResellerStateResponse, BotResellerToggleRequest, BotResellerUsageResponse,
    BotResellerUsageRow, BotResellerUserItem, BotResellerUserRequest, BotResellerUserResponse,
    BotResellerUsersRequest, BotResellerUsersResponse,
};
use crate::models::webapp::common::WebAppAuthRequest;
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

const LOCK_NAME: &str = "bot_reseller";
const USAGE_DAYS: i64 = 7;

pub fn router() -> Router {
    Router::new()
        .post("/webapp/bot-reseller/state", bot_reseller_state)
        .post("/webapp/bot-reseller/users", bot_reseller_users)
        .post("/webapp/bot-reseller/user", bot_reseller_user)
        .post("/webapp/bot-reseller/user/create", bot_reseller_create)
        .post("/webapp/bot-reseller/user/edit", bot_reseller_edit)
        .post("/webapp/bot-reseller/user/toggle", bot_reseller_toggle)
        .post("/webapp/bot-reseller/user/revoke", bot_reseller_revoke)
        .post("/webapp/bot-reseller/user/reset", bot_reseller_reset)
        .post("/webapp/bot-reseller/user/delete", bot_reseller_delete)
        .post("/webapp/bot-reseller/usage", bot_reseller_usage)
        .post("/webapp/bot-reseller/user/extend", bot_reseller_extend)
        .post("/webapp/bot-reseller/offers", bot_reseller_offers)
        .post("/webapp/bot-reseller/request", bot_reseller_request)
        .post("/webapp/bot-reseller/renew-alerts", bot_reseller_renew_alerts)
}

async fn user_id(
    state: &ApiState,
    caller: &Caller,
    init_data: Option<&str>,
    session_token: Option<&str>,
) -> ResellerResult<i64> {
    match authenticate_user(state, &caller.auth, init_data, session_token).await {
        Ok(Some(user_id)) if user_id != 0 => Ok(user_id),
        Ok(_) => Err(ResellerError::refused(fa("api_common.bad_login"))),
        Err(AuthError::Internal(err)) => Err(ResellerError::Internal(err)),
        Err(err) => Err(ResellerError::refused(err.user_message())),
    }
}

fn finish<T: Failure>(name: &str, result: ResellerResult<T>) -> Json<T> {
    match result {
        Ok(response) => Json(response),
        Err(ResellerError::Refused(message)) => Json(T::failure(message)),
        Err(ResellerError::Internal(err)) => {
            tracing::error!("webapp bot reseller {name} failed: {err:#}");
            Json(T::failure(GENERIC_ERROR))
        }
    }
}

async fn locked<T, F>(state: &ApiState, user_id: i64, call: F) -> ResellerResult<T>
where
    F: Future<Output = ResellerResult<T>>,
{
    let Some(lock) = acquire_user_lock(state, user_id, LOCK_NAME, Some(60)).await else {
        return Err(ResellerError::refused(fa("api_common.previous_request_running")));
    };
    let result = call.await;
    release_user_lock(state, lock).await;
    result
}

fn item(
    user: &BotResellerUser,
    context: &ResellerContext,
    panel_user: Option<&UserResponse>,
) -> BotResellerUserItem {
    let service = context.services.get(&user.service_id);
    let price = match (context.terms(user.service_id), service) {
        (Some(terms), _) => terms.price_per_gb,
        (None, Some(service)) => service.price_per_gb,
        (None, None) => 0,
    };
    let mut item = BotResellerUserItem {
        id: user.id,
        name: user.display_name.clone(),
        username: user.username.clone(),
        service_id: user.service_id,
        service_name: service.map_or_else(|| "-".to_string(), |s| s.name.clone()),
        note: user.note.clone(),
        disabled_by: user.disabled_by.clone(),
        cost: core::user_cost(user, price as f64),
        ..BotResellerUserItem::default()
    };
    if let Some(panel_user) = panel_user {
        item.live = true;
        item.status = Some(panel_user.status.as_str().to_string());
        item.used_bytes = panel_user.used_traffic;
        item.limit_bytes = panel_user.data_limit.unwrap_or(0);
        item.expire = core::expire_timestamp(panel_user);
        item.online_at = panel_user.online_at.as_ref().map(|online| online.timestamp());
    }
    item
}

async fn bot_reseller_state(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppAuthRequest>,
) -> Json<BotResellerStateResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let context = match core::load_context(&state, user_id, false).await {
            Ok(context) => context,
            Err(ResellerError::Refused(_)) => {
                return Ok(BotResellerStateResponse {
                    is_reseller: false,
                    ..BotResellerStateResponse::default()
                });
            }
            Err(err) => return Err(err),
        };
        let db = &state.app.db;
        let since = now_secs() - 86400;
        let balance = repo::balances(db, &[user_id])
            .await?
            .get(&user_id)
            .copied()
            .unwrap_or(0);
        let counts = repo::count_users(db, context.reseller.id).await?;
        let rows = repo::usage_rows(db, context.reseller.id, since, None).await?;
        let mut bytes_by_service: HashMap<i64, i64> = HashMap::new();
        let mut amount_24h = 0.0;
        for row in &rows {
            *bytes_by_service.entry(row.service_id).or_default() += row.bytes;
            amount_24h += row.amount;
        }
        let burn = amount_24h / 24.0;
        let services: Vec<BotResellerServiceItem> = context
            .approved()
            .into_iter()
            .map(|grant| {
                let service = &context.services[&grant.service_id];
                let terms = grant_terms(grant, service);
                BotResellerServiceItem {
                    id: service.id,
                    name: service.name.clone(),
                    price_per_gb: terms.price_per_gb,
                    max_users: terms.max_users,
                    max_user_gb: terms.max_user_gb,
                    max_user_days: terms.max_user_days,
                    users: counts.get(&service.id).copied().unwrap_or(0),
                    usage_24h_bytes: bytes_by_service.get(&service.id).copied().unwrap_or(0),
                }
            })
            .collect();
        let pending = context
            .grants
            .iter()
            .filter(|grant| grant.status == GRANT_PENDING)
            .filter_map(|grant| context.services.get(&grant.service_id))
            .map(|service| service.name.clone())
            .collect();
        let reseller = &context.reseller;
        let minimum = min_start_balance(&state).await;
        Ok(BotResellerStateResponse {
            is_reseller: !services.is_empty(),
            min_start_balance: minimum,
            start_short: if services.is_empty() {
                0
            } else {
                start_short(balance, minimum, counts.values().sum())
            },
            renew_alerts: reseller.renew_alerts,
            status: Some(reseller.status.clone()),
            balance,
            burn_per_hour: py_round(burn),
            runway_hours: (burn > 0.0 && balance > 0).then(|| py_round_ndigits(balance as f64 / burn, 2)),
            usage_24h_bytes: bytes_by_service.values().sum(),
            usage_24h_amount: py_round(amount_24h),
            services,
            pending,
            username_prefix: affix_value(&reseller.username_prefix, reseller.telegram_id),
            username_suffix: affix_value(&reseller.username_suffix, reseller.telegram_id),
            ..BotResellerStateResponse::default()
        })
    }
    .await;
    finish("BotResellerStateResponse", result)
}

async fn bot_reseller_users(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BotResellerUsersRequest>,
) -> Json<BotResellerUsersResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let context = core::load_context(&state, user_id, true).await?;
        let users = repo::list_users(&state.app.db, context.reseller.id, request.service_id).await?;
        let mut by_panel: Vec<(i64, Vec<i64>)> = Vec::new();
        for user in &users {
            match by_panel.iter_mut().find(|(code, _)| *code == user.panel_code) {
                Some((_, ids)) => ids.push(user.panel_user_id),
                None => by_panel.push((user.panel_code, vec![user.panel_user_id])),
            }
        }
        let mut live: HashMap<(i64, i64), UserResponse> = HashMap::new();
        let mut live_error = false;
        for (panel_code, ids) in by_panel {
            let Some(mut panel) = load_panel(&state, panel_code).await? else {
                live_error = true;
                continue;
            };
            let (found, failed) = fetch_users(&state, &mut panel, &ids, false).await;
            live_error = live_error || !failed.is_empty();
            for (panel_user_id, panel_user) in found {
                live.insert((panel_code, panel_user_id), panel_user);
            }
        }
        Ok(BotResellerUsersResponse {
            users: users
                .iter()
                .map(|user| {
                    item(
                        user,
                        &context,
                        live.get(&(user.panel_code, user.panel_user_id))
                            .filter(|panel_user| is_same_user(user, panel_user)),
                    )
                })
                .collect(),
            live_error,
            ..BotResellerUsersResponse::default()
        })
    }
    .await;
    finish("BotResellerUsersResponse", result)
}

async fn bot_reseller_user(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BotResellerUserRequest>,
) -> Json<BotResellerUserResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let context = core::load_context(&state, user_id, true).await?;
        let (user, panel, panel_user) = core::user_live(&state, &context, request.id).await?;
        Ok(BotResellerUserResponse {
            user: Some(item(&user, &context, panel_user.as_ref())),
            subscription_url: panel_user
                .as_ref()
                .map(|panel_user| core::subscription_url(&panel, panel_user)),
            ..BotResellerUserResponse::default()
        })
    }
    .await;
    finish("BotResellerUserResponse", result)
}

async fn bot_reseller_create(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BotResellerCreateRequest>,
) -> Json<BotResellerUserResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        locked(&state, user_id, async {
            let context = core::load_context(&state, user_id, true).await?;
            let (row, url) = core::create_user(
                &state,
                &context,
                request.service_id,
                &request.name,
                request.gb,
                request.days,
                request.note.as_deref(),
            )
            .await?;
            Ok(BotResellerUserResponse {
                user: Some(item(&row, &context, None)),
                subscription_url: Some(url),
                ..BotResellerUserResponse::default()
            })
        })
        .await
    }
    .await;
    finish("BotResellerUserResponse", result)
}

async fn bot_reseller_edit(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BotResellerEditRequest>,
) -> Json<BotResellerOk> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        locked(&state, user_id, async {
            let context = core::load_context(&state, user_id, true).await?;
            core::edit_user(
                &state,
                &context,
                request.id,
                request.gb,
                request.days,
                request.note.as_deref(),
            )
            .await?;
            Ok(BotResellerOk::default())
        })
        .await
    }
    .await;
    finish("BotResellerOk", result)
}

async fn bot_reseller_toggle(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BotResellerToggleRequest>,
) -> Json<BotResellerOk> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        locked(&state, user_id, async {
            let context = core::load_context(&state, user_id, true).await?;
            core::set_user_enabled(&state, &context, request.id, request.enabled).await?;
            Ok(BotResellerOk::default())
        })
        .await
    }
    .await;
    finish("BotResellerOk", result)
}

async fn bot_reseller_revoke(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BotResellerUserRequest>,
) -> Json<BotResellerUserResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        locked(&state, user_id, async {
            let context = core::load_context(&state, user_id, true).await?;
            let url = core::revoke_link(&state, &context, request.id).await?;
            Ok(BotResellerUserResponse {
                subscription_url: Some(url),
                ..BotResellerUserResponse::default()
            })
        })
        .await
    }
    .await;
    finish("BotResellerUserResponse", result)
}

async fn bot_reseller_reset(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BotResellerUserRequest>,
) -> Json<BotResellerOk> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        locked(&state, user_id, async {
            let context = core::load_context(&state, user_id, true).await?;
            core::reset_user_usage(&state, &context, request.id).await?;
            Ok(BotResellerOk::default())
        })
        .await
    }
    .await;
    finish("BotResellerOk", result)
}

async fn bot_reseller_delete(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BotResellerUserRequest>,
) -> Json<BotResellerOk> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        locked(&state, user_id, async {
            let context = core::load_context(&state, user_id, true).await?;
            core::delete_user(&state, &context, request.id).await?;
            Ok(BotResellerOk::default())
        })
        .await
    }
    .await;
    finish("BotResellerOk", result)
}

async fn bot_reseller_usage(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppAuthRequest>,
) -> Json<BotResellerUsageResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let context = core::load_context(&state, user_id, false).await?;
        let since = now_secs() - USAGE_DAYS * 86400;
        let rows = repo::usage_rows(&state.app.db, context.reseller.id, since, None).await?;
        Ok(BotResellerUsageResponse {
            rows: rows
                .iter()
                .map(|row| BotResellerUsageRow {
                    hour: row.hour,
                    service_id: row.service_id,
                    service_name: context
                        .services
                        .get(&row.service_id)
                        .map_or_else(|| "-".to_string(), |s| s.name.clone()),
                    bytes: row.bytes,
                    amount: py_round(row.amount),
                })
                .collect(),
            ..BotResellerUsageResponse::default()
        })
    }
    .await;
    finish("BotResellerUsageResponse", result)
}

async fn bot_reseller_extend(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BotResellerExtendRequest>,
) -> Json<BotResellerOk> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        locked(&state, user_id, async {
            let context = core::load_context(&state, user_id, true).await?;
            core::extend_user(&state, &context, request.id, request.gb, request.days).await?;
            Ok(BotResellerOk::default())
        })
        .await
    }
    .await;
    finish("BotResellerOk", result)
}

async fn bot_reseller_offers(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppAuthRequest>,
) -> Json<BotResellerOffersResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        if !requests::sale_open(&state).await {
            return Ok(BotResellerOffersResponse::default());
        }
        let db = &state.app.db;
        let mut grants = HashMap::new();
        if let Some(reseller) = repo::get_reseller_by_user(db, user_id).await? {
            for grant in repo::list_grants(db, Some(reseller.id), None, None).await? {
                grants.insert(grant.service_id, grant);
            }
        }
        let offers = repo::list_services(db, None, true)
            .await?
            .into_iter()
            .map(|service| {
                let grant = grants.remove(&service.id);
                BotResellerOfferItem {
                    id: service.id,
                    name: service.name,
                    description: service.description.filter(|text| !text.is_empty()),
                    price_per_gb: service.price_per_gb,
                    max_users: service.max_users,
                    max_user_gb: service.max_user_gb,
                    max_user_days: service.max_user_days,
                    status: grant.as_ref().map(|grant| grant.status.clone()),
                    reject_reason: grant.and_then(|grant| grant.reject_reason),
                }
            })
            .collect();
        Ok(BotResellerOffersResponse {
            open: true,
            min_start_balance: min_start_balance(&state).await,
            offers,
            ..BotResellerOffersResponse::default()
        })
    }
    .await;
    finish("BotResellerOffersResponse", result)
}

async fn bot_reseller_request(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BotResellerServiceRequest>,
) -> Json<BotResellerOk> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        locked(&state, user_id, async {
            if !requests::sale_open(&state).await {
                return Err(ResellerError::refused(fa("api_bot_resellers.sale_closed")));
            }
            requests::request_service(&state, user_id, request.service_id).await?;
            Ok(BotResellerOk::default())
        })
        .await
    }
    .await;
    finish("BotResellerOk", result)
}

async fn bot_reseller_renew_alerts(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BotResellerRenewAlertsRequest>,
) -> Json<BotResellerOk> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let context = core::load_context(&state, user_id, true).await?;
        let values = vec![("renew_alerts", request.enabled.into())];
        if !repo::update_reseller(&state.app.db, context.reseller.id, values).await {
            return Err(ResellerError::refused(fa("api_bot_resellers.save_failed")));
        }
        Ok(BotResellerOk::default())
    }
    .await;
    finish("BotResellerOk", result)
}
