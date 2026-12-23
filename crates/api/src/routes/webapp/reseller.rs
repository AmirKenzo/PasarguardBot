use pgb_core::i18n::fa;
use std::collections::{BTreeSet, HashMap};

use axum::extract::State;
use indexmap::IndexMap;
use pgb_domain::format::time_date;
use pgb_domain::models::{Panels, ResellerAccount, ResellerEvent, ResellerPlan, Settings};
use pgb_domain::pyfmt::{py_round, py_round_ndigits, py_strip};
use pgb_domain::repo::{
    reseller_accounts, reseller_billing_snapshots, reseller_events, reseller_plans, settings,
    user as user_repo,
};
use pgb_services::billing::reseller_purchase::{
    ResellerPurchase, compute_data_limit, purchase_reseller_account,
};
use pgb_services::panels::{Panel, load_panel};
use pgb_services::reseller::accounts::grace_seconds;
use pgb_services::reseller::addons::{
    ADDON_MAX_QUANTITY, AddonOrder, AddonQuote, CAPACITY_PRESETS, addon_max_quantity, buy_addon, quote_addon,
};
use pgb_services::reseller::ledger::describe_charges;
use pgb_services::reseller::manage::{
    ACTION_BUY_CAPACITY, ACTION_CHANGE_PASSWORD, ACTION_CREDENTIALS, ACTION_DELETE, ACTION_EXTRA_DAYS,
    ACTION_EXTRA_VOLUME, ACTION_PAUSE, ACTION_RENEW, ACTION_RESUME, ACTION_USAGE_CAP, ACTION_USAGE_REPORT,
    account_actions, account_plan, delete_account, delete_confirmation_matches, get_owned_account,
    is_admin_locked, load_account_live_info, pause_account, reset_password, resume_account, reveal_password,
};
use pgb_services::reseller::plan_rules::{
    ADDON_DAYS, ADDON_USERS, ADDON_VOLUME, PAYG_MODES, addon_price, panel_reseller_button_enabled,
    panel_reseller_sale_enabled, plan_features,
};
use pgb_services::reseller::pricing::{
    calculate_purchase_price, requires_volume_input, requires_wallet_for_purchase,
};
use pgb_services::reseller::purchase_quote::{
    PriceQuote, UsernameLookupFailed, admin_username_exists, apply_reseller_discount,
    quote_reseller_purchase, reseller_sale_open, sale_open, username_lookup_failed_message,
};
use pgb_services::reseller::renewal::renew_reseller_account;
use pgb_services::reseller::runway::estimate_runway;
use pgb_services::reseller::usage_cap::set_reseller_usage_cap;
use pgb_services::users::locks::{acquire_user_lock, release_user_lock};
use rand::Rng;
use regex::Regex;
use serde_json::Value;

use super::GENERIC_ERROR;
use crate::auth::webapp::{AuthError, authenticate_user};
use crate::extract::{Body, Caller};
use crate::models::webapp::common::WebAppAuthRequest;
use crate::models::webapp::reseller::{
    ResellerAccountItem, ResellerEventItem, ResellerPanelItem, ResellerPlanFeatures, ResellerPlanItem,
    ResellerRenewPlanItem, ResellerUsageRow, WebAppResellerAccountResponse, WebAppResellerAccountsResponse,
    WebAppResellerActionResponse, WebAppResellerAddonPreviewResponse, WebAppResellerAddonRequest,
    WebAppResellerBuyConfirmResponse, WebAppResellerBuyOptionsResponse, WebAppResellerBuyPreviewResponse,
    WebAppResellerBuyRequest, WebAppResellerCapacityPreviewResponse, WebAppResellerCapacityRequest,
    WebAppResellerCodeRequest, WebAppResellerDeleteRequest, WebAppResellerEventsResponse,
    WebAppResellerPageRequest, WebAppResellerPasswordResponse, WebAppResellerRenewPreviewResponse,
    WebAppResellerRenewRequest, WebAppResellerUsageCapRequest, WebAppResellerUsageResponse,
    WebAppResellerUsernameRequest, WebAppResellerUsernameResponse,
};
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

const ADDON_PRESETS: [(&str, &[i64]); 3] = [
    (ADDON_DAYS, &[7, 15, 30, 60, 90, 180]),
    (ADDON_VOLUME, &[10, 25, 50, 100, 200, 500]),
    (ADDON_USERS, &CAPACITY_PRESETS),
];

pub fn router() -> Router {
    Router::new()
        .post("/webapp/reseller/buy/options", reseller_buy_options)
        .post("/webapp/reseller/buy/username", reseller_buy_username)
        .post("/webapp/reseller/buy/preview", reseller_buy_preview)
        .post("/webapp/reseller/buy/confirm", reseller_buy_confirm)
        .post("/webapp/reseller/accounts", reseller_accounts_list)
        .post("/webapp/reseller/account", reseller_account)
        .post("/webapp/reseller/account/password", reseller_password)
        .post("/webapp/reseller/account/password/reset", reseller_password_reset)
        .post("/webapp/reseller/account/pause", reseller_pause)
        .post("/webapp/reseller/account/resume", reseller_resume)
        .post("/webapp/reseller/account/renew/preview", reseller_renew_preview)
        .post("/webapp/reseller/account/renew/confirm", reseller_renew_confirm)
        .post("/webapp/reseller/account/usage-cap", reseller_usage_cap)
        .post("/webapp/reseller/account/addon/preview", reseller_addon_preview)
        .post("/webapp/reseller/account/addon/confirm", reseller_addon_confirm)
        .post(
            "/webapp/reseller/account/capacity/preview",
            reseller_capacity_preview,
        )
        .post(
            "/webapp/reseller/account/capacity/confirm",
            reseller_capacity_confirm,
        )
        .post("/webapp/reseller/account/usage", reseller_usage)
        .post("/webapp/reseller/account/events", reseller_events_list)
        .post("/webapp/reseller/account/delete", reseller_delete)
}

enum Refusal {
    Refused(String),
    UsernameLookup,
    Internal(anyhow::Error),
}

type Outcome<T> = Result<T, Refusal>;

fn refused(message: impl Into<String>) -> Refusal {
    Refusal::Refused(message.into())
}

impl<E: Into<anyhow::Error>> From<E> for Refusal {
    fn from(err: E) -> Self {
        Self::Internal(err.into())
    }
}

fn lookup_failed(_: UsernameLookupFailed) -> Refusal {
    Refusal::UsernameLookup
}

fn finish<T: Failure>(name: &str, result: Outcome<T>) -> Json<T> {
    match result {
        Ok(response) => Json(response),
        Err(Refusal::Refused(message)) => Json(T::failure(message)),
        Err(Refusal::UsernameLookup) => Json(T::failure(username_lookup_failed_message())),
        Err(Refusal::Internal(err)) => {
            tracing::error!("webapp reseller {name} failed: {err:#}");
            Json(T::failure(GENERIC_ERROR))
        }
    }
}

async fn user_id(
    state: &ApiState,
    caller: &Caller,
    init_data: Option<&str>,
    session_token: Option<&str>,
) -> Outcome<i64> {
    match authenticate_user(state, &caller.auth, init_data, session_token).await {
        Ok(Some(user_id)) if user_id != 0 => Ok(user_id),
        Ok(_) => Err(refused(fa("api_common.bad_login"))),
        Err(AuthError::Internal(err)) => Err(Refusal::Internal(err)),
        Err(err) => Err(refused(err.user_message())),
    }
}

struct Owned {
    account: ResellerAccount,
    panel: Option<Panel>,
    plan: Option<ResellerPlan>,
}

impl Owned {
    fn panel_row(&self) -> Option<&Panels> {
        self.panel.as_ref().map(|panel| &panel.row)
    }
}

async fn owned(state: &ApiState, code: i64, user_id: i64, action: Option<&str>) -> Outcome<Owned> {
    let Some(account) = get_owned_account(state, code, user_id).await else {
        return Err(refused(fa("api_resellers.reseller_not_found")));
    };
    let panel = load_panel(state, account.panel_code).await?;
    let plan = account_plan(state, &account).await;
    let owned = Owned { account, panel, plan };
    if let Some(action) = action
        && !account_actions(&owned.account, owned.panel_row(), owned.plan.as_ref()).contains(action)
    {
        if is_admin_locked(&owned.account) {
            return Err(refused(fa("api_resellers.paused_by_admin")));
        }
        return Err(refused(fa("api_resellers.action_not_allowed")));
    }
    Ok(owned)
}

async fn balance(state: &ApiState, user_id: i64) -> Outcome<i64> {
    Ok(user_repo::read_user(&state.app.db, user_id)
        .await?
        .and_then(|user| user.amount)
        .unwrap_or(0))
}

async fn locked<T>(
    state: &ApiState,
    user_id: i64,
    name: &str,
    ttl: i64,
    call: impl Future<Output = Outcome<T>>,
) -> Outcome<T> {
    let Some(lock) = acquire_user_lock(state, user_id, name, Some(ttl)).await else {
        return Err(refused(fa("api_common.previous_request_running")));
    };
    let result = call.await;
    release_user_lock(state, lock).await;
    result
}

fn plan_name(plan: &ResellerPlan) -> Option<String> {
    let text = py_strip(plan.display_button_text.as_deref().unwrap_or(""));
    let first: String = text.split('\n').next().unwrap_or("").chars().take(48).collect();
    (!first.is_empty()).then_some(first)
}

fn features_for(plan: &ResellerPlan, panel: Option<&Panels>) -> ResellerPlanFeatures {
    let mut values = plan_features(plan);
    if let Some(panel) = panel {
        if !panel_reseller_button_enabled(panel, ADDON_DAYS) {
            values.extra_day_price = 0;
        }
        if !panel_reseller_button_enabled(panel, ADDON_VOLUME) {
            values.extra_gb_price = 0;
        }
        if !panel_reseller_button_enabled(panel, ADDON_USERS) {
            values.extra_user_price = 0;
        }
        if !panel_reseller_button_enabled(panel, "usage_cap") {
            values.usage_cap = false;
        }
    }
    ResellerPlanFeatures {
        renewable: values.renewable,
        expires: values.expires,
        unlimited_volume: values.unlimited_volume,
        usage_cap: values.usage_cap,
        needs_wallet: values.needs_wallet,
        extra_day_price: values.extra_day_price,
        extra_gb_price: values.extra_gb_price,
        extra_user_price: values.extra_user_price,
    }
}

fn plan_item(plan: &ResellerPlan, panel: Option<&Panels>) -> ResellerPlanItem {
    ResellerPlanItem {
        id: plan.id,
        pricing_mode: plan.pricing_mode.clone(),
        name: plan_name(plan),
        price: plan.price.trunc() as i64,
        unit_price: plan.unit_price.trunc() as i64,
        min_volume: plan.min_volume,
        max_volume: plan.max_volume,
        volume_step: if plan.volume_step != 0.0 {
            plan.volume_step
        } else {
            1.0
        },
        data_limit_bytes: plan.data_limit,
        max_users: plan.max_users,
        duration_days: plan.duration,
        needs_volume: requires_volume_input(plan),
        needs_wallet: requires_wallet_for_purchase(plan),
        features: features_for(plan, panel),
    }
}

fn renew_item(plan: &ResellerPlan, account: Option<&ResellerAccount>) -> ResellerRenewPlanItem {
    ResellerRenewPlanItem {
        id: plan.id,
        name: plan_name(plan),
        price: calculate_purchase_price(plan, None),
        data_limit_bytes: compute_data_limit(plan, account.and_then(|a| a.purchased_volume)),
        duration_days: plan.duration,
        pricing_mode: Some(plan.pricing_mode.clone()),
        max_users: plan.max_users,
        enabled: plan.enable,
    }
}

fn grace_days(settings: Option<&Settings>) -> i64 {
    grace_seconds(settings).div_euclid(86400)
}

fn min_wallet_balance(settings: Option<&Settings>) -> i64 {
    settings
        .and_then(|s| s.get_i64("reseller_min_wallet_balance"))
        .unwrap_or(0)
}

fn account_item(account: &ResellerAccount, panel_name: Option<String>) -> ResellerAccountItem {
    ResellerAccountItem {
        code: account.code,
        username: account.username.clone(),
        panel_name,
        pricing_mode: account.pricing_mode.clone(),
        status: account.status.clone(),
        expiration_timestamp: account.expiration_time,
        max_users: account.max_users.unwrap_or(0),
        created_timestamp: account.createtime,
        extra_users: account.extra_users.unwrap_or(0),
    }
}

fn event_item(event: &ResellerEvent) -> ResellerEventItem {
    ResellerEventItem {
        id: event.id,
        kind: event.kind.clone(),
        title: event.title.clone(),
        data: reseller_events::load_data(event),
        created_at: event.created_at,
    }
}

fn check_username(username: &str) -> Outcome<String> {
    static USERNAME: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_]{1,30}[A-Za-z0-9]$").expect("valid username pattern")
    });
    let username = py_strip(username);
    if !USERNAME.is_match(username) {
        return Err(refused(fa("api_resellers.username_rule")));
    }
    Ok(username.to_string())
}

fn renew_plan<'a>(
    account: &ResellerAccount,
    plan: Option<&'a ResellerPlan>,
    plan_id: i64,
) -> Outcome<&'a ResellerPlan> {
    if account.plan_id.is_none_or(|id| id == 0 || id != plan_id) {
        return Err(refused(fa("api_resellers.renew_own_plan_only")));
    }
    let Some(plan) = plan else {
        return Err(refused(fa("api_resellers.account_plan_not_found")));
    };
    if plan.pricing_mode != account.pricing_mode || plan.panel_code != account.panel_code {
        return Err(refused(fa("api_resellers.plan_mismatch")));
    }
    if calculate_purchase_price(plan, None) <= 0 {
        return Err(refused(fa("api_resellers.bad_plan_price")));
    }
    Ok(plan)
}

fn renewal_after(
    account: &ResellerAccount,
    plan: &ResellerPlan,
    used_traffic: i64,
    live_limit: Option<i64>,
) -> Outcome<(Option<i64>, Option<i64>, i64, i64)> {
    let expiry_before = account.expiration_time.filter(|t| *t != 0);
    let mut expiry_after = expiry_before;
    if plan.duration > 0 {
        let now = time_date(None)?.stamp;
        expiry_after = Some(expiry_before.unwrap_or(now).max(now) + plan.duration * 86400);
    }
    let limit_before = live_limit.unwrap_or_else(|| account.data_limit.unwrap_or(0));
    let added = compute_data_limit(plan, account.purchased_volume);
    let limit_after = if added <= 0 {
        limit_before
    } else {
        (if limit_before > 0 {
            limit_before
        } else {
            used_traffic
        }) + added
    };
    Ok((expiry_before, expiry_after, limit_before, limit_after))
}

fn runway_hours(hours_left: Option<f64>) -> Option<f64> {
    hours_left.map(|hours| py_round_ndigits(hours, 2))
}

async fn reseller_buy_options(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppAuthRequest>,
) -> Json<WebAppResellerBuyOptionsResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let db = &state.app.db;
        let settings = settings::get_settings(db).await;
        if !sale_open(settings.as_deref()) {
            return Ok(WebAppResellerBuyOptionsResponse {
                enabled: false,
                ..WebAppResellerBuyOptionsResponse::default()
            });
        }
        let mut panels = Vec::new();
        for panel_code in reseller_plans::get_panels_with_plans(db, true).await {
            let Some(panel) = load_panel(&state, panel_code)
                .await?
                .filter(|panel| panel_reseller_sale_enabled(&panel.row))
            else {
                continue;
            };
            let plans = reseller_plans::get_all_plans(db, Some(panel_code), true).await;
            if !plans.is_empty() {
                panels.push(ResellerPanelItem {
                    code: panel.code(),
                    name: panel.name().to_string(),
                    plans: plans
                        .iter()
                        .map(|plan| plan_item(plan, Some(&panel.row)))
                        .collect(),
                });
            }
        }
        Ok(WebAppResellerBuyOptionsResponse {
            enabled: !panels.is_empty(),
            min_wallet_balance: min_wallet_balance(settings.as_deref()),
            grace_days: grace_days(settings.as_deref()),
            balance: balance(&state, user_id).await?,
            panels,
            ..WebAppResellerBuyOptionsResponse::default()
        })
    }
    .await;
    finish("WebAppResellerBuyOptionsResponse", result)
}

async fn reseller_buy_username(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerUsernameRequest>,
) -> Json<WebAppResellerUsernameResponse> {
    let result = async {
        user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let Some(mut panel) = load_panel(&state, request.panel_code)
            .await?
            .filter(|panel| panel_reseller_sale_enabled(&panel.row))
        else {
            return Err(refused(fa("api_resellers.panel_not_for_sale")));
        };
        for _ in 0..6 {
            let username = format!("res{}", rand::rng().random_range(1000..=999_999));
            if !admin_username_exists(&state, &mut panel, &username)
                .await
                .map_err(lookup_failed)?
            {
                return Ok(WebAppResellerUsernameResponse {
                    username: Some(username),
                    ..WebAppResellerUsernameResponse::default()
                });
            }
        }
        Err(refused(fa("api_resellers.username_not_generated")))
    }
    .await;
    finish("WebAppResellerUsernameResponse", result)
}

async fn reseller_buy_preview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerBuyRequest>,
) -> Json<WebAppResellerBuyPreviewResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let username = check_username(&request.username)?;
        let mut quote = quote_reseller_purchase(
            &state,
            user_id,
            request.panel_code,
            request.plan_id,
            request.volume,
            request.discount_code.as_deref(),
        )
        .await?
        .map_err(Refusal::Refused)?;
        if admin_username_exists(&state, &mut quote.panel, &username)
            .await
            .map_err(lookup_failed)?
        {
            return Err(refused(fa("api_resellers.username_taken")));
        }
        let balance = balance(&state, user_id).await?;
        let price = quote.price.final_price;
        Ok(WebAppResellerBuyPreviewResponse {
            panel_name: Some(quote.panel.name().to_string()),
            plan: Some(plan_item(&quote.plan, Some(&quote.panel.row))),
            username: Some(username),
            volume: quote.volume,
            base_price: quote.price.base_price,
            final_price: price,
            discount_percent: quote.price.discount_percent,
            balance,
            balance_after: balance - price,
            can_pay: balance >= price && quote.wallet_error.is_none(),
            wallet_error: quote.wallet_error,
            ..WebAppResellerBuyPreviewResponse::default()
        })
    }
    .await;
    finish("WebAppResellerBuyPreviewResponse", result)
}

async fn reseller_buy_confirm(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerBuyRequest>,
) -> Json<WebAppResellerBuyConfirmResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let username = check_username(&request.username)?;
        let (outcome, amount) = locked(&state, user_id, "reseller_buy", 60, async {
            let quote = quote_reseller_purchase(
                &state,
                user_id,
                request.panel_code,
                request.plan_id,
                request.volume,
                request.discount_code.as_deref(),
            )
            .await?
            .map_err(Refusal::Refused)?;
            if let Some(error) = quote.wallet_error {
                return Err(refused(error));
            }
            let order = ResellerPurchase {
                user_id,
                amount: quote.price.final_price,
                reseller_plan_id: Value::from(quote.plan.id),
                reseller_panel_code: Value::from(quote.panel.code()),
                reseller_username: username.clone(),
                reseller_volume: quote.volume.map_or(Value::Null, Value::from),
                discount_code: quote.price.discount_code.clone(),
            };
            let outcome = purchase_reseller_account(&state, &order, quote.volume).await?;
            Ok((outcome, quote.price.final_price))
        })
        .await?;
        if !outcome.ok {
            return Err(refused(outcome.message));
        }
        Ok(WebAppResellerBuyConfirmResponse {
            account_code: Some(outcome.account_code),
            panel_url: Some(outcome.panel_url),
            username: Some(username),
            password: Some(outcome.password),
            amount_paid: amount,
            new_balance: Some(outcome.new_balance),
            ..WebAppResellerBuyConfirmResponse::default()
        })
    }
    .await;
    finish("WebAppResellerBuyConfirmResponse", result)
}

async fn reseller_accounts_list(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppAuthRequest>,
) -> Json<WebAppResellerAccountsResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let mut accounts = reseller_accounts::get_accounts_by_user(&state.app.db, user_id).await;
        let mut names: HashMap<i64, String> = HashMap::new();
        for account in &accounts {
            if let std::collections::hash_map::Entry::Vacant(slot) = names.entry(account.panel_code) {
                let name = load_panel(&state, account.panel_code)
                    .await?
                    .map_or_else(|| account.panel_code.to_string(), |p| p.name().to_string());
                slot.insert(name);
            }
        }
        let balance = balance(&state, user_id).await?;
        let runway = estimate_runway(&state, balance, &accounts).await;
        accounts.sort_by_key(|account| std::cmp::Reverse(account.createtime.unwrap_or(0)));
        Ok(WebAppResellerAccountsResponse {
            accounts: accounts
                .iter()
                .map(|account| account_item(account, names.get(&account.panel_code).cloned()))
                .collect(),
            balance,
            burn_per_hour: py_round(runway.burn_per_hour),
            runway_hours: runway_hours(runway.hours_left),
            can_buy: reseller_sale_open(&state).await,
            ..WebAppResellerAccountsResponse::default()
        })
    }
    .await;
    finish("WebAppResellerAccountsResponse", result)
}

async fn reseller_account(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerCodeRequest>,
) -> Json<WebAppResellerAccountResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let owned = owned(&state, request.code, user_id, None).await?;
        let (account, plan) = (&owned.account, owned.plan.as_ref());
        let actions: BTreeSet<&str> = account_actions(account, owned.panel_row(), plan);
        let settings = settings::get_settings(&state.app.db).await;
        let mut response = WebAppResellerAccountResponse {
            account: Some(account_item(
                account,
                owned.panel.as_ref().map(|p| p.name().to_string()),
            )),
            actions: actions.iter().map(|action| action.to_string()).collect(),
            admin_locked: is_admin_locked(account),
            usage_cap_bytes: account.usage_cap_bytes,
            purchased_volume: account.purchased_volume,
            extra_users: account.extra_users.unwrap_or(0),
            grace_days: grace_days(settings.as_deref()),
            min_wallet_balance: min_wallet_balance(settings.as_deref()),
            addon_max_quantity: ADDON_MAX_QUANTITY
                .iter()
                .map(|(addon, max)| (addon.to_string(), *max))
                .collect(),
            ..WebAppResellerAccountResponse::default()
        };
        if let Some(plan) = plan {
            let item = plan_item(plan, owned.panel_row());
            response.features = Some(item.features);
            response.plan = Some(item);
            response.plan_max_users = plan.max_users;
            response.addon_presets = ADDON_PRESETS
                .iter()
                .filter(|(addon, _)| actions.contains(addon_action(addon)))
                .map(|(addon, presets)| {
                    let max = addon_max_quantity(addon).unwrap_or(0);
                    let values = presets.iter().copied().filter(|v| *v <= max).collect();
                    (addon.to_string(), values)
                })
                .collect::<IndexMap<_, _>>();
        }

        match load_account_live_info(&state, account).await {
            Ok(info) => {
                response.panel_url = actions.contains(ACTION_CREDENTIALS).then_some(info.login_url);
                response.used_traffic_bytes = info.used_traffic;
                response.data_limit_bytes = info.data_limit;
                response.total_users = info.total_users;
                response.rate = info.live_rate;
                response.balance = info.balance;
                response.billed_total = info.billed_total;
                response.grace_days_left = info.grace_days_left;
            }
            Err(err) => {
                tracing::warn!("webapp reseller live info failed code={}: {err:#}", account.code);
                response.live = false;
            }
        }

        if PAYG_MODES.contains(&account.pricing_mode.as_str()) {
            let current = match response.balance {
                Some(current) => current,
                None => balance(&state, user_id).await?,
            };
            response.balance = Some(current);
            let user_accounts = reseller_accounts::get_accounts_by_user(&state.app.db, user_id).await;
            let runway = estimate_runway(&state, current, &user_accounts).await;
            response.runway_hours = runway_hours(runway.hours_left);
        }

        if actions.contains(ACTION_RENEW)
            && let Some(plan) = plan
        {
            response.renew_plans = match renew_plan(account, Some(plan), plan.id) {
                Ok(plan) => vec![renew_item(plan, Some(account))],
                Err(_) => Vec::new(),
            };
        }
        if actions.contains(ACTION_BUY_CAPACITY) {
            response.capacity_price_per_user = addon_price(plan, ADDON_USERS);
            response.capacity_presets = CAPACITY_PRESETS.to_vec();
        }

        let (events, _) =
            reseller_events::list_events(&state.app.db, Some(account.code), None, None, 10, 0).await;
        response.events = events.iter().map(event_item).collect();
        Ok(response)
    }
    .await;
    finish("WebAppResellerAccountResponse", result)
}

async fn reseller_password(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerCodeRequest>,
) -> Json<WebAppResellerPasswordResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let owned = owned(&state, request.code, user_id, Some(ACTION_CREDENTIALS)).await?;
        Ok(WebAppResellerPasswordResponse {
            password: Some(reveal_password(&owned.account)?),
            ..WebAppResellerPasswordResponse::default()
        })
    }
    .await;
    finish("WebAppResellerPasswordResponse", result)
}

async fn reseller_password_reset(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerCodeRequest>,
) -> Json<WebAppResellerPasswordResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let owned = owned(&state, request.code, user_id, Some(ACTION_CHANGE_PASSWORD)).await?;
        let (ok, message, password) = reset_password(&state, &owned.account, Some(user_id)).await?;
        if !ok {
            return Err(refused(message));
        }
        Ok(WebAppResellerPasswordResponse {
            password,
            message: Some(message),
            ..WebAppResellerPasswordResponse::default()
        })
    }
    .await;
    finish("WebAppResellerPasswordResponse", result)
}

fn action_done(ok: bool, message: String) -> Outcome<WebAppResellerActionResponse> {
    if !ok {
        return Err(refused(message));
    }
    Ok(WebAppResellerActionResponse {
        message: Some(message),
        ..WebAppResellerActionResponse::default()
    })
}

async fn reseller_pause(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerCodeRequest>,
) -> Json<WebAppResellerActionResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let owned = owned(&state, request.code, user_id, Some(ACTION_PAUSE)).await?;
        let (ok, message) = pause_account(&state, &owned.account).await?;
        action_done(ok, message)
    }
    .await;
    finish("WebAppResellerActionResponse", result)
}

async fn reseller_resume(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerCodeRequest>,
) -> Json<WebAppResellerActionResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let owned = owned(&state, request.code, user_id, Some(ACTION_RESUME)).await?;
        let (ok, message) = resume_account(&state, &owned.account).await?;
        action_done(ok, message)
    }
    .await;
    finish("WebAppResellerActionResponse", result)
}

async fn renew_price(
    state: &ApiState,
    user_id: i64,
    plan: &ResellerPlan,
    discount_code: Option<&str>,
) -> Outcome<PriceQuote> {
    apply_reseller_discount(
        state,
        user_id,
        calculate_purchase_price(plan, None),
        discount_code,
    )
    .await
    .map_err(Refusal::Refused)
}

async fn reseller_renew_preview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerRenewRequest>,
) -> Json<WebAppResellerRenewPreviewResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let owned = owned(&state, request.code, user_id, Some(ACTION_RENEW)).await?;
        let account = &owned.account;
        let plan = renew_plan(account, owned.plan.as_ref(), request.plan_id)?;
        let price = renew_price(&state, user_id, plan, request.discount_code.as_deref()).await?;
        let balance = balance(&state, user_id).await?;
        let (mut used_traffic, mut live_limit) = (0, None);
        if plan.data_limit > 0
            && let Ok(info) = load_account_live_info(&state, account).await
        {
            used_traffic = info.used_traffic;
            live_limit = Some(info.data_limit);
        }
        let (expiry_before, expiry_after, limit_before, limit_after) =
            renewal_after(account, plan, used_traffic, live_limit)?;
        Ok(WebAppResellerRenewPreviewResponse {
            plan: Some(renew_item(plan, Some(account))),
            base_price: price.base_price,
            final_price: price.final_price,
            discount_percent: price.discount_percent,
            balance,
            balance_after: balance - price.final_price,
            can_pay: balance >= price.final_price,
            expiry_before,
            expiry_after,
            data_limit_before: limit_before,
            data_limit_after: limit_after,
            max_users: account.max_users.unwrap_or(0),
            ..WebAppResellerRenewPreviewResponse::default()
        })
    }
    .await;
    finish("WebAppResellerRenewPreviewResponse", result)
}

async fn reseller_renew_confirm(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerRenewRequest>,
) -> Json<WebAppResellerActionResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let owned = owned(&state, request.code, user_id, Some(ACTION_RENEW)).await?;
        let account = &owned.account;
        let plan = renew_plan(account, owned.plan.as_ref(), request.plan_id)?;
        let price = renew_price(&state, user_id, plan, request.discount_code.as_deref()).await?;
        let (ok, message) = renew_reseller_account(
            &state,
            account.code,
            plan.id,
            user_id,
            price.discount_code.as_deref(),
            Some(user_id),
        )
        .await?;
        if !ok {
            return Err(refused(message));
        }
        Ok(WebAppResellerActionResponse {
            message: Some(message),
            new_balance: Some(balance(&state, user_id).await?),
            ..WebAppResellerActionResponse::default()
        })
    }
    .await;
    finish("WebAppResellerActionResponse", result)
}

async fn reseller_usage_cap(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerUsageCapRequest>,
) -> Json<WebAppResellerActionResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let mut owned = owned(&state, request.code, user_id, Some(ACTION_USAGE_CAP)).await?;
        let gigabytes = request.usage_cap_gb.filter(|gb| *gb > 0.0);
        let (ok, message) =
            set_reseller_usage_cap(&state, &mut owned.account, gigabytes, Some(user_id)).await?;
        action_done(ok, message)
    }
    .await;
    finish("WebAppResellerActionResponse", result)
}

fn addon_action(addon: &str) -> &'static str {
    match addon {
        ADDON_DAYS => ACTION_EXTRA_DAYS,
        ADDON_VOLUME => ACTION_EXTRA_VOLUME,
        _ => ACTION_BUY_CAPACITY,
    }
}

async fn quote_for(
    state: &ApiState,
    user_id: i64,
    code: i64,
    addon: &str,
    quantity: i64,
) -> Outcome<(AddonQuote, i64)> {
    let owned = owned(state, code, user_id, Some(addon_action(addon))).await?;
    let quote =
        quote_addon(&owned.account, owned.plan.as_ref(), addon, quantity)?.map_err(Refusal::Refused)?;
    Ok((quote, balance(state, user_id).await?))
}

async fn confirm_addon(
    state: &ApiState,
    user_id: i64,
    code: i64,
    addon: &str,
    quantity: i64,
) -> Outcome<WebAppResellerActionResponse> {
    let mut owned = owned(state, code, user_id, Some(addon_action(addon))).await?;
    let (ok, message) = buy_addon(
        state,
        &owned.account,
        owned.panel.as_mut(),
        owned.plan.as_ref(),
        AddonOrder {
            addon,
            quantity,
            telegram_id: user_id,
            actor_id: Some(user_id),
            source: "webapp",
        },
    )
    .await?;
    if !ok {
        return Err(refused(message));
    }
    Ok(WebAppResellerActionResponse {
        message: Some(message),
        new_balance: Some(balance(state, user_id).await?),
        ..WebAppResellerActionResponse::default()
    })
}

async fn reseller_addon_preview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerAddonRequest>,
) -> Json<WebAppResellerAddonPreviewResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let (quote, balance) =
            quote_for(&state, user_id, request.code, &request.addon, request.quantity).await?;
        Ok(WebAppResellerAddonPreviewResponse {
            addon: Some(quote.addon),
            quantity: quote.quantity,
            unit_price: quote.unit_price,
            total: quote.total,
            before: quote.before,
            after: quote.after,
            balance,
            balance_after: balance - quote.total,
            can_pay: balance >= quote.total,
            ..WebAppResellerAddonPreviewResponse::default()
        })
    }
    .await;
    finish("WebAppResellerAddonPreviewResponse", result)
}

async fn reseller_addon_confirm(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerAddonRequest>,
) -> Json<WebAppResellerActionResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        confirm_addon(&state, user_id, request.code, &request.addon, request.quantity).await
    }
    .await;
    finish("WebAppResellerActionResponse", result)
}

async fn reseller_capacity_preview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerCapacityRequest>,
) -> Json<WebAppResellerCapacityPreviewResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let (quote, balance) =
            quote_for(&state, user_id, request.code, ADDON_USERS, request.quantity).await?;
        Ok(WebAppResellerCapacityPreviewResponse {
            price_per_user: quote.unit_price,
            total_price: quote.total,
            limit_before: quote.before,
            limit_after: quote.after,
            balance,
            can_pay: balance >= quote.total,
            ..WebAppResellerCapacityPreviewResponse::default()
        })
    }
    .await;
    finish("WebAppResellerCapacityPreviewResponse", result)
}

async fn reseller_capacity_confirm(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerCapacityRequest>,
) -> Json<WebAppResellerActionResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        confirm_addon(&state, user_id, request.code, ADDON_USERS, request.quantity).await
    }
    .await;
    finish("WebAppResellerActionResponse", result)
}

async fn reseller_usage(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerPageRequest>,
) -> Json<WebAppResellerUsageResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let owned = owned(&state, request.code, user_id, Some(ACTION_USAGE_REPORT)).await?;
        let db = &state.app.db;
        let code = owned.account.code;
        let offset = (request.page - 1) * request.limit;
        let snapshots = reseller_billing_snapshots::get_snapshots(db, code, request.limit + 1, offset).await;
        let (_, total_billed) = reseller_billing_snapshots::get_usage_totals(db, code).await;
        let page = &snapshots[..snapshots.len().min(request.limit as usize)];
        let rows = describe_charges(&state, page)
            .await
            .into_iter()
            .map(|entry| ResellerUsageRow {
                snapshot_at: entry.charged_at,
                period_start: entry.period_start,
                kind: entry.kind.to_string(),
                used_bytes: entry.used_bytes.unwrap_or(0),
                billed_minutes: entry.minutes,
                unit_price: entry.unit_price.map(|price| py_round_ndigits(price, 2)),
                rate_estimated: entry.rate_estimated,
                amount: entry.amount,
                is_debt: entry.is_debt,
            })
            .collect();
        Ok(WebAppResellerUsageResponse {
            rows,
            total_billed,
            has_more: snapshots.len() as i64 > request.limit,
            ..WebAppResellerUsageResponse::default()
        })
    }
    .await;
    finish("WebAppResellerUsageResponse", result)
}

async fn reseller_events_list(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerPageRequest>,
) -> Json<WebAppResellerEventsResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let owned = owned(&state, request.code, user_id, None).await?;
        let (events, total) = reseller_events::list_events(
            &state.app.db,
            Some(owned.account.code),
            None,
            None,
            request.limit,
            (request.page - 1) * request.limit,
        )
        .await;
        Ok(WebAppResellerEventsResponse {
            events: events.iter().map(event_item).collect(),
            total,
            ..WebAppResellerEventsResponse::default()
        })
    }
    .await;
    finish("WebAppResellerEventsResponse", result)
}

async fn reseller_delete(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<WebAppResellerDeleteRequest>,
) -> Json<WebAppResellerActionResponse> {
    let result = async {
        let user_id = user_id(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let owned = owned(&state, request.code, user_id, Some(ACTION_DELETE)).await?;
        if !delete_confirmation_matches(&owned.account, &request.confirm_username) {
            return Err(refused(fa("api_resellers.delete_confirm_mismatch")));
        }
        let (ok, message) = delete_account(&state, &owned.account, Some(user_id)).await?;
        action_done(ok, message.replace('`', ""))
    }
    .await;
    finish("WebAppResellerActionResponse", result)
}
